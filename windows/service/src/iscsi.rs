//! Loopback iSCSI backend bridging [`hyperdrive_iscsi::BlockBackend`] to the
//! service's active pinned HDP connection.
//!
//! The iSCSI server runs one thread per TCP connection and executes SCSI
//! commands sequentially, while the control API can issue remote I/O from
//! other threads. Every backend operation therefore holds the shared
//! connection mutex for its whole duration, exactly like the runtime's remote
//! I/O helpers.
//!
//! Large SCSI transfers are split into remote requests of at most
//! [`MAX_REMOTE_IO_BLOCKS`] blocks, the phone's advertised
//! `max_request_blocks`, and HDP's maximum payload size. A multi-chunk write
//! that fails part-way may have already persisted earlier chunks; the SCSI
//! command still completes with an error sense.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use hdp::payload::codes;
use hdp::session::SessionState;
use hyperdrive_control_api::IscsiMetrics;
use hyperdrive_iscsi::{BackendError, BlockBackend, Geometry, MetricsSnapshot};
use hyperdrive_translator::TranslatorError;
use hyperdrive_windows_connection::{ConnectionError, PinnedConnection};

use crate::runtime::{ActiveConnection, MAX_REMOTE_IO_BLOCKS};

/// Block size reported while no phone is connected.
const DISCONNECTED_BLOCK_SIZE: u32 = 4096;
/// Cap on bytes per remote request (HDP's maximum frame payload).
const MAX_REMOTE_IO_BYTES: u64 = hdp::MAX_PAYLOAD_LEN as u64;

/// iSCSI block backend backed by the service's shared HDP connection.
#[derive(Debug)]
pub struct ServiceIscsiBackend {
    connection: Arc<Mutex<Option<ActiveConnection>>>,
    next_transaction_id: Arc<AtomicU64>,
    read_only: bool,
}

impl ServiceIscsiBackend {
    /// Creates a backend sharing the runtime's connection mutex and
    /// transaction counter. `read_only` forces the exported disk read-only.
    #[must_use]
    pub(crate) fn new(
        connection: Arc<Mutex<Option<ActiveConnection>>>,
        next_transaction_id: Arc<AtomicU64>,
        read_only: bool,
    ) -> Self {
        Self {
            connection,
            next_transaction_id,
            read_only,
        }
    }

    fn lock_connection(&self) -> Result<MutexGuard<'_, Option<ActiveConnection>>, BackendError> {
        self.connection.lock().map_err(|_| BackendError::Internal)
    }

    fn next_transaction_id(&self) -> u64 {
        loop {
            let value = self.next_transaction_id.fetch_add(1, Ordering::Relaxed);
            if value != 0 {
                return value;
            }
        }
    }

    fn with_active<T>(
        &self,
        operation: impl FnOnce(&mut PinnedConnection, RemoteLimits) -> Result<T, BackendError>,
    ) -> Result<T, BackendError> {
        let mut guard = self.lock_connection()?;
        let Some(active) = guard.as_mut() else {
            return Err(BackendError::NotConnected);
        };
        if let Err(error) = active.connection.ensure_ready() {
            if active.connection.session_state().is_terminal() {
                let _ = guard.take();
            }
            return Err(map_connection_error(error));
        }
        let limits = {
            let ready = active
                .connection
                .ready_info()
                .ok_or(BackendError::NotConnected)?;
            RemoteLimits::from_active(
                ready.block_size,
                ready.total_blocks,
                ready.max_request_blocks,
                ready.read_only,
                ready.trim_allowed,
                self.read_only,
            )?
        };
        let result = operation(&mut active.connection, limits);
        if active.connection.session_state().is_terminal() {
            let _ = guard.take();
        }
        result
    }
}

impl BlockBackend for ServiceIscsiBackend {
    fn geometry(&self) -> Geometry {
        let guard = match self.connection.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Some(active) = guard.as_ref() else {
            return disconnected_geometry(self.read_only);
        };
        if active.connection.session_state() != SessionState::Active {
            return disconnected_geometry(self.read_only);
        }
        let Some(ready) = active.connection.ready_info() else {
            return disconnected_geometry(self.read_only);
        };
        if ready.block_size == 0 {
            return disconnected_geometry(self.read_only);
        }
        Geometry {
            block_size: ready.block_size,
            total_blocks: ready.total_blocks.max(1),
            read_only: ready.read_only || self.read_only,
            trim_allowed: ready.trim_allowed && !ready.read_only && !self.read_only,
            connected: true,
        }
    }

    fn read(&self, lba: u64, blocks: u32, out: &mut [u8]) -> Result<(), BackendError> {
        if blocks == 0 {
            return Ok(());
        }
        self.with_active(|connection, limits| {
            limits.validate_range(lba, blocks)?;
            let expected = limits.expected_bytes(blocks)?;
            if out.len() != expected {
                return Err(BackendError::Internal);
            }
            let mut offset = 0_usize;
            let mut current_lba = lba;
            let mut remaining = blocks;
            while remaining > 0 {
                let chunk = remaining.min(limits.chunk_blocks);
                let data = connection
                    .read(current_lba, u64::from(chunk))
                    .map_err(map_connection_error)?;
                let chunk_bytes = limits.expected_bytes(chunk)?;
                if data.len() != chunk_bytes {
                    return Err(BackendError::Internal);
                }
                let end = offset
                    .checked_add(chunk_bytes)
                    .ok_or(BackendError::Internal)?;
                let destination = out.get_mut(offset..end).ok_or(BackendError::Internal)?;
                destination.copy_from_slice(&data);
                offset = end;
                current_lba = current_lba
                    .checked_add(u64::from(chunk))
                    .ok_or(BackendError::Internal)?;
                remaining -= chunk;
            }
            Ok(())
        })
    }

    fn write(&self, lba: u64, blocks: u32, data: &[u8], fua: bool) -> Result<(), BackendError> {
        if blocks == 0 {
            return Ok(());
        }
        self.with_active(|connection, limits| {
            if limits.read_only {
                return Err(BackendError::ReadOnly);
            }
            limits.validate_range(lba, blocks)?;
            let expected = limits.expected_bytes(blocks)?;
            if data.len() != expected {
                return Err(BackendError::Internal);
            }
            let mut offset = 0_usize;
            let mut current_lba = lba;
            let mut remaining = blocks;
            while remaining > 0 {
                let chunk = remaining.min(limits.chunk_blocks);
                let chunk_bytes = limits.expected_bytes(chunk)?;
                let end = offset
                    .checked_add(chunk_bytes)
                    .ok_or(BackendError::Internal)?;
                let slice = data.get(offset..end).ok_or(BackendError::Internal)?;
                let written = connection
                    .write(current_lba, slice.to_vec(), fua)
                    .map_err(map_connection_error)?;
                if written != u64::from(chunk) {
                    return Err(BackendError::Internal);
                }
                offset = end;
                current_lba = current_lba
                    .checked_add(u64::from(chunk))
                    .ok_or(BackendError::Internal)?;
                remaining -= chunk;
            }
            Ok(())
        })
    }

    fn flush(&self) -> Result<(), BackendError> {
        self.with_active(|connection, _limits| {
            let transaction_id = self.next_transaction_id();
            connection
                .flush(transaction_id)
                .map_err(map_connection_error)?;
            Ok(())
        })
    }

    fn unmap(&self, lba: u64, blocks: u32) -> Result<(), BackendError> {
        if blocks == 0 {
            return Ok(());
        }
        self.with_active(|connection, limits| {
            if limits.read_only {
                return Err(BackendError::ReadOnly);
            }
            if !limits.trim_allowed {
                return Err(BackendError::TrimNotAllowed);
            }
            limits.validate_range(lba, blocks)?;
            let mut current_lba = lba;
            let mut remaining = blocks;
            while remaining > 0 {
                let chunk = remaining.min(limits.chunk_blocks);
                let unmapped = connection
                    .unmap(current_lba, u64::from(chunk))
                    .map_err(map_connection_error)?;
                if unmapped != u64::from(chunk) {
                    return Err(BackendError::Internal);
                }
                current_lba = current_lba
                    .checked_add(u64::from(chunk))
                    .ok_or(BackendError::Internal)?;
                remaining -= chunk;
            }
            Ok(())
        })
    }
}

fn disconnected_geometry(read_only: bool) -> Geometry {
    Geometry {
        block_size: DISCONNECTED_BLOCK_SIZE,
        total_blocks: 0,
        read_only,
        trim_allowed: false,
        connected: false,
    }
}

/// Limits derived from the active phone session for one backend operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RemoteLimits {
    block_size: u32,
    total_blocks: u64,
    chunk_blocks: u32,
    read_only: bool,
    trim_allowed: bool,
}

impl RemoteLimits {
    fn from_active(
        block_size: u32,
        total_blocks: u64,
        max_request_blocks: u32,
        phone_read_only: bool,
        phone_trim_allowed: bool,
        forced_read_only: bool,
    ) -> Result<Self, BackendError> {
        if block_size == 0 {
            return Err(BackendError::NotConnected);
        }
        let max_by_bytes = (MAX_REMOTE_IO_BYTES / u64::from(block_size)).max(1);
        let max_by_bytes = u32::try_from(max_by_bytes).unwrap_or(u32::MAX);
        let chunk_blocks = MAX_REMOTE_IO_BLOCKS
            .min(max_request_blocks.max(1))
            .min(max_by_bytes)
            .max(1);
        Ok(Self {
            block_size,
            total_blocks,
            chunk_blocks,
            read_only: phone_read_only || forced_read_only,
            trim_allowed: phone_trim_allowed && !phone_read_only && !forced_read_only,
        })
    }

    fn validate_range(&self, lba: u64, blocks: u32) -> Result<(), BackendError> {
        let end = lba
            .checked_add(u64::from(blocks))
            .ok_or(BackendError::OutOfRange)?;
        if end > self.total_blocks {
            Err(BackendError::OutOfRange)
        } else {
            Ok(())
        }
    }

    fn expected_bytes(&self, blocks: u32) -> Result<usize, BackendError> {
        let block_size = usize::try_from(self.block_size).map_err(|_| BackendError::Internal)?;
        usize::try_from(blocks)
            .ok()
            .and_then(|blocks| blocks.checked_mul(block_size))
            .ok_or(BackendError::Internal)
    }
}

fn map_connection_error(error: ConnectionError) -> BackendError {
    match error {
        ConnectionError::ConnectionClosed
        | ConnectionError::HandshakeFailed(_)
        | ConnectionError::ResetRejected(_)
        | ConnectionError::InvalidEndpoint
        | ConnectionError::Tls(_) => BackendError::NotConnected,
        ConnectionError::Translator(translator) => map_translator_error(translator),
        ConnectionError::Io(_) | ConnectionError::Frame(_) => BackendError::MediumError,
        ConnectionError::InvalidRequest(_)
        | ConnectionError::InvalidResponse(_)
        | ConnectionError::RandomFailure => BackendError::Internal,
    }
}

fn map_translator_error(error: TranslatorError) -> BackendError {
    match error {
        TranslatorError::OutOfRange => BackendError::OutOfRange,
        TranslatorError::ReadOnly => BackendError::ReadOnly,
        TranslatorError::TrimNotAllowed => BackendError::TrimNotAllowed,
        TranslatorError::QueueFull => BackendError::Busy,
        TranslatorError::RequestTimedOut | TranslatorError::RequestAbandoned => {
            BackendError::Timeout
        }
        TranslatorError::NotReady
        | TranslatorError::SessionUnavailable
        | TranslatorError::Session(_) => BackendError::NotConnected,
        TranslatorError::Remote { code, .. } => map_remote_code(code),
        TranslatorError::InvalidConfiguration(_)
        | TranslatorError::InvalidRequest(_)
        | TranslatorError::OperationIdExhausted
        | TranslatorError::InvalidServerResponse(_) => BackendError::Internal,
    }
}

fn map_remote_code(code: u32) -> BackendError {
    match code {
        codes::INVALID_LBA | codes::OUT_OF_RANGE | codes::CAPACITY_EXCEEDED => {
            BackendError::OutOfRange
        }
        codes::READ_ONLY => BackendError::ReadOnly,
        codes::NOT_READY
        | codes::UNAUTHENTICATED
        | codes::FORBIDDEN
        | codes::SESSION_EXPIRED
        | codes::TRANSPORT_ERROR => BackendError::NotConnected,
        codes::BUSY | codes::JOURNAL_FULL => BackendError::Busy,
        codes::CANCELLED | codes::TIMEOUT => BackendError::Timeout,
        codes::UNSUPPORTED_VERSION | codes::UNSUPPORTED_MESSAGE => BackendError::Unsupported,
        codes::IO_ERROR | codes::INTEGRITY_ERROR => BackendError::MediumError,
        // INVALID_REQUEST, MALFORMED_PAYLOAD, INTERNAL, and unknown codes are
        // reported as INTERNAL error sense.
        _ => BackendError::Internal,
    }
}

/// Converts a target metrics snapshot into the serializable control API form.
#[must_use]
pub(crate) fn metrics_to_control(snapshot: &MetricsSnapshot) -> IscsiMetrics {
    IscsiMetrics {
        active_connections: snapshot.active_connections,
        active_sessions: snapshot.active_sessions,
        normal_sessions: snapshot.normal_sessions,
        discovery_sessions: snapshot.discovery_sessions,
        commands_total: snapshot.commands_total,
        scsi_commands: snapshot.scsi_commands,
        reads: snapshot.reads,
        writes: snapshot.writes,
        flushes: snapshot.flushes,
        unmaps: snapshot.unmaps,
        bytes_read: snapshot.bytes_read,
        bytes_written: snapshot.bytes_written,
        logins: snapshot.logins,
        logouts: snapshot.logouts,
        rejected_logins: snapshot.rejected_logins,
        protocol_errors: snapshot.protocol_errors,
        last_error: snapshot.last_error.clone(),
        last_error_unix_ms: snapshot.last_error_unix_ms,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn remote_limits_respect_window_phone_limit_and_payload_cap() {
        // Phone limit below the service window.
        let limits = RemoteLimits::from_active(4096, 100, 4, false, true, false).unwrap();
        assert_eq!(limits.chunk_blocks, 4);
        assert_eq!(limits.expected_bytes(4).unwrap(), 16_384);
        assert!(limits.validate_range(96, 4).is_ok());
        assert_eq!(limits.validate_range(97, 4), Err(BackendError::OutOfRange));
        assert_eq!(
            limits.validate_range(u64::MAX, 1),
            Err(BackendError::OutOfRange)
        );

        // Phone limit above the service window is clamped to 1024 blocks.
        let limits = RemoteLimits::from_active(4096, 100, 65_536, false, true, false).unwrap();
        assert_eq!(limits.chunk_blocks, MAX_REMOTE_IO_BLOCKS);

        // A zero max_request_blocks still makes progress one block at a time.
        let limits = RemoteLimits::from_active(4096, 100, 0, false, true, false).unwrap();
        assert_eq!(limits.chunk_blocks, 1);

        // Larger block sizes are capped by HDP's maximum payload size.
        let limits = RemoteLimits::from_active(65_536, 100, 1024, false, true, false).unwrap();
        assert_eq!(limits.chunk_blocks, 64);
        assert_eq!(limits.expected_bytes(64).unwrap(), 4 * 1024 * 1024);
        assert_eq!(
            RemoteLimits::from_active(0, 100, 4, false, true, false),
            Err(BackendError::NotConnected)
        );
    }

    #[test]
    fn remote_limits_combine_forced_read_only_and_trim_policy() {
        let writable = RemoteLimits::from_active(4096, 8, 4, false, true, false).unwrap();
        assert!(!writable.read_only);
        assert!(writable.trim_allowed);

        let phone_read_only = RemoteLimits::from_active(4096, 8, 4, true, true, false).unwrap();
        assert!(phone_read_only.read_only);
        assert!(!phone_read_only.trim_allowed);

        let forced = RemoteLimits::from_active(4096, 8, 4, false, true, true).unwrap();
        assert!(forced.read_only);
        assert!(!forced.trim_allowed);

        let no_trim = RemoteLimits::from_active(4096, 8, 4, false, false, false).unwrap();
        assert!(!no_trim.read_only);
        assert!(!no_trim.trim_allowed);
    }

    #[test]
    fn connection_errors_map_to_scsi_backend_errors() {
        let cases: [(ConnectionError, BackendError); 15] = [
            (
                ConnectionError::ConnectionClosed,
                BackendError::NotConnected,
            ),
            (
                ConnectionError::ResetRejected(codes::INTEGRITY_ERROR),
                BackendError::NotConnected,
            ),
            (ConnectionError::InvalidEndpoint, BackendError::NotConnected),
            (
                ConnectionError::Translator(TranslatorError::OutOfRange),
                BackendError::OutOfRange,
            ),
            (
                ConnectionError::Translator(TranslatorError::ReadOnly),
                BackendError::ReadOnly,
            ),
            (
                ConnectionError::Translator(TranslatorError::TrimNotAllowed),
                BackendError::TrimNotAllowed,
            ),
            (
                ConnectionError::Translator(TranslatorError::QueueFull),
                BackendError::Busy,
            ),
            (
                ConnectionError::Translator(TranslatorError::RequestTimedOut),
                BackendError::Timeout,
            ),
            (
                ConnectionError::Translator(TranslatorError::RequestAbandoned),
                BackendError::Timeout,
            ),
            (
                ConnectionError::Translator(TranslatorError::SessionUnavailable),
                BackendError::NotConnected,
            ),
            (
                ConnectionError::Translator(TranslatorError::NotReady),
                BackendError::NotConnected,
            ),
            (
                ConnectionError::Translator(TranslatorError::InvalidServerResponse("bad")),
                BackendError::Internal,
            ),
            (
                ConnectionError::InvalidResponse("bad"),
                BackendError::Internal,
            ),
            (
                ConnectionError::Translator(TranslatorError::Remote {
                    code: codes::OUT_OF_RANGE,
                    retry_after_ms: 0,
                    message: "range".to_owned(),
                }),
                BackendError::OutOfRange,
            ),
            (
                ConnectionError::Translator(TranslatorError::Remote {
                    code: codes::BUSY,
                    retry_after_ms: 0,
                    message: "busy".to_owned(),
                }),
                BackendError::Busy,
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(map_connection_error(error), expected);
        }
    }

    #[test]
    fn remote_hdp_codes_map_to_scsi_backend_errors() {
        assert_eq!(
            map_remote_code(codes::INVALID_LBA),
            BackendError::OutOfRange
        );
        assert_eq!(
            map_remote_code(codes::CAPACITY_EXCEEDED),
            BackendError::OutOfRange
        );
        assert_eq!(map_remote_code(codes::READ_ONLY), BackendError::ReadOnly);
        assert_eq!(
            map_remote_code(codes::NOT_READY),
            BackendError::NotConnected
        );
        assert_eq!(
            map_remote_code(codes::SESSION_EXPIRED),
            BackendError::NotConnected
        );
        assert_eq!(
            map_remote_code(codes::TRANSPORT_ERROR),
            BackendError::NotConnected
        );
        assert_eq!(map_remote_code(codes::JOURNAL_FULL), BackendError::Busy);
        assert_eq!(map_remote_code(codes::CANCELLED), BackendError::Timeout);
        assert_eq!(
            map_remote_code(codes::UNSUPPORTED_MESSAGE),
            BackendError::Unsupported
        );
        assert_eq!(map_remote_code(codes::IO_ERROR), BackendError::MediumError);
        assert_eq!(
            map_remote_code(codes::INTEGRITY_ERROR),
            BackendError::MediumError
        );
        assert_eq!(
            map_remote_code(codes::MALFORMED_PAYLOAD),
            BackendError::Internal
        );
        assert_eq!(map_remote_code(9_999), BackendError::Internal);
    }
}
