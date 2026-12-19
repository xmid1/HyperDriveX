//! Pure driver/service request executor for the versioned IOCTL ABI.
//!
//! The Storport miniport copies each SCSI request into an ABI v1 packet and
//! returns it through `HDX_CMD_GET_PENDING_REQUEST`. This module validates
//! the packet, maps it to a backend operation (the pinned remote HDP
//! connection), and builds the `HDX_CMD_COMPLETE_REQUEST` payload. Keeping
//! this logic pure makes it testable with mock backends without a kernel
//! driver.

use hdp::session::SessionState;
use hyperdrive_translator::TranslatorError;
use hyperdrive_windows_abi::{
    AbiError, HdxCompletionHeader, HdxRequestHeader, HDX_ABI_VERSION, HDX_MAX_REQUEST_BLOCKS,
    HDX_OP_FLUSH, HDX_OP_READ, HDX_OP_UNMAP, HDX_OP_WRITE, HDX_PACKET_HEADER_SIZE,
    HDX_REQ_FLAG_FUA, HDX_STATUS_BUSY, HDX_STATUS_CANCELLED, HDX_STATUS_INTERNAL,
    HDX_STATUS_INVALID_REQUEST, HDX_STATUS_IO_ERROR, HDX_STATUS_NOT_CONNECTED,
    HDX_STATUS_OUT_OF_RANGE, HDX_STATUS_SUCCESS, HDX_STATUS_TIMEOUT, HDX_STATUS_UNSUPPORTED,
    HDX_SUPPORTED_BLOCK_SIZE,
};
use hyperdrive_windows_connection::{ConnectionError, PinnedConnection};

/// Geometry and policy advertised by the connected backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BridgeGeometry {
    pub block_size: u32,
    pub total_blocks: u64,
    pub read_only: bool,
    pub trim_allowed: bool,
}

impl BridgeGeometry {
    /// Geometry used while no phone is connected.
    #[must_use]
    pub const fn disconnected() -> Self {
        Self {
            block_size: HDX_SUPPORTED_BLOCK_SIZE,
            total_blocks: 0,
            read_only: false,
            trim_allowed: false,
        }
    }

    /// Resolves an ABI request range against this geometry.
    pub fn validate_range(&self, lba: u64, block_count: u32) -> Result<(), BackendError> {
        if self.block_size != HDX_SUPPORTED_BLOCK_SIZE {
            return Err(BackendError::Unsupported);
        }
        if block_count == 0 || block_count > HDX_MAX_REQUEST_BLOCKS {
            return Err(BackendError::Unsupported);
        }
        match lba.checked_add(u64::from(block_count)) {
            Some(end) if end <= self.total_blocks => Ok(()),
            _ => Err(BackendError::OutOfRange),
        }
    }
}

/// Errors a block backend can report to the bridge executor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    NotConnected,
    Io(String),
    Timeout,
    OutOfRange,
    Unsupported,
    Cancelled,
    Busy,
    Internal,
}

impl BackendError {
    /// Maps a backend error to an ABI completion status.
    #[must_use]
    pub const fn status(&self) -> u32 {
        match self {
            Self::NotConnected => HDX_STATUS_NOT_CONNECTED,
            Self::Io(_) => HDX_STATUS_IO_ERROR,
            Self::Timeout => HDX_STATUS_TIMEOUT,
            Self::OutOfRange => HDX_STATUS_OUT_OF_RANGE,
            Self::Unsupported => HDX_STATUS_UNSUPPORTED,
            Self::Cancelled => HDX_STATUS_CANCELLED,
            Self::Busy => HDX_STATUS_BUSY,
            Self::Internal => HDX_STATUS_INTERNAL,
        }
    }
}

/// Backing block operations used by [`process_request_packet`].
pub trait BlockBackend {
    fn read_blocks(&mut self, lba: u64, block_count: u32) -> Result<Vec<u8>, BackendError>;
    fn write_blocks(
        &mut self,
        lba: u64,
        block_count: u32,
        data: &[u8],
        fua: bool,
    ) -> Result<(), BackendError>;
    fn flush(&mut self) -> Result<u64, BackendError>;
    fn unmap(&mut self, lba: u64, block_count: u32) -> Result<(), BackendError>;
}

/// Backend wrapper around a pinned remote HDP connection.
#[derive(Debug)]
pub struct RemoteBackend<'a> {
    connection: &'a mut PinnedConnection,
    flush_transaction_id: u64,
}

impl<'a> RemoteBackend<'a> {
    #[must_use]
    pub fn new(connection: &'a mut PinnedConnection, flush_transaction_id: u64) -> Self {
        Self {
            connection,
            flush_transaction_id,
        }
    }

    fn ensure_active(&self) -> Result<(), BackendError> {
        if self.connection.session_state() == SessionState::Active {
            Ok(())
        } else {
            Err(BackendError::NotConnected)
        }
    }
}

impl BlockBackend for RemoteBackend<'_> {
    fn read_blocks(&mut self, lba: u64, block_count: u32) -> Result<Vec<u8>, BackendError> {
        self.ensure_active()?;
        self.connection
            .read(lba, u64::from(block_count))
            .map_err(map_connection_error)
    }

    fn write_blocks(
        &mut self,
        lba: u64,
        block_count: u32,
        data: &[u8],
        fua: bool,
    ) -> Result<(), BackendError> {
        self.ensure_active()?;
        let expected = usize::try_from(block_count)
            .ok()
            .and_then(|count| count.checked_mul(HDX_SUPPORTED_BLOCK_SIZE as usize))
            .ok_or(BackendError::Internal)?;
        if data.len() != expected {
            return Err(BackendError::Internal);
        }
        let written = self
            .connection
            .write(lba, data.to_vec(), fua)
            .map_err(map_connection_error)?;
        if written == u64::from(block_count) {
            Ok(())
        } else {
            Err(BackendError::Internal)
        }
    }

    fn flush(&mut self) -> Result<u64, BackendError> {
        self.ensure_active()?;
        self.connection
            .flush(self.flush_transaction_id)
            .map_err(map_connection_error)
    }

    fn unmap(&mut self, lba: u64, block_count: u32) -> Result<(), BackendError> {
        self.ensure_active()?;
        let unmapped = self
            .connection
            .unmap(lba, u64::from(block_count))
            .map_err(map_connection_error)?;
        if unmapped == u64::from(block_count) {
            Ok(())
        } else {
            Err(BackendError::Internal)
        }
    }
}

fn map_connection_error(error: ConnectionError) -> BackendError {
    match error {
        ConnectionError::ConnectionClosed | ConnectionError::HandshakeFailed(_) => {
            BackendError::NotConnected
        }
        ConnectionError::Translator(translator) => match translator {
            TranslatorError::OutOfRange => BackendError::OutOfRange,
            TranslatorError::ReadOnly | TranslatorError::TrimNotAllowed => {
                BackendError::Unsupported
            }
            TranslatorError::RequestTimedOut => BackendError::Timeout,
            TranslatorError::RequestAbandoned => BackendError::Cancelled,
            TranslatorError::QueueFull => BackendError::Busy,
            TranslatorError::SessionUnavailable | TranslatorError::NotReady => {
                BackendError::NotConnected
            }
            other => BackendError::Io(other.to_string()),
        },
        ConnectionError::Io(error) => BackendError::Io(error.to_string()),
        ConnectionError::Tls(_) => BackendError::NotConnected,
        other => BackendError::Io(other.to_string()),
    }
}

fn completion(
    request: &HdxRequestHeader,
    status: u32,
    block_count: u32,
    committed_sequence: u64,
) -> HdxCompletionHeader {
    HdxCompletionHeader {
        abi_version: HDX_ABI_VERSION,
        header_size: HDX_PACKET_HEADER_SIZE as u32,
        total_size: HDX_PACKET_HEADER_SIZE as u32,
        request_id: request.request_id,
        status,
        block_count,
        payload_len: 0,
        reserved0: 0,
        lba: request.lba,
        committed_sequence,
        reserved1: 0,
        reserved2: 0,
    }
}

fn finish(request: &HdxRequestHeader, header: HdxCompletionHeader, payload: &[u8]) -> Vec<u8> {
    let _ = request;
    header.encode_packet(payload)
}

/// Validates and executes one ABI request packet.
///
/// `backend` is `None` while disconnected. Returns a complete completion
/// packet ready for `HDX_CMD_COMPLETE_REQUEST`. Truncated packets whose first
/// 16 bytes still carry a nonzero request ID produce an `INVALID_REQUEST`
/// completion so the driver slot can be resolved; packets with no usable
/// request ID are returned as an error to the caller.
pub fn process_request_packet(
    backend: Option<&mut dyn BlockBackend>,
    geometry: &BridgeGeometry,
    packet: &[u8],
) -> Result<Vec<u8>, AbiError> {
    let raw = match HdxRequestHeader::decode(packet) {
        Ok(raw) => raw,
        Err(AbiError::Truncated) => {
            return match salvage_request_header(packet) {
                Some((request_id, lba)) => {
                    Ok(
                        HdxCompletionHeader::new(request_id, HDX_STATUS_INVALID_REQUEST, lba)
                            .encode_packet(&[]),
                    )
                }
                None => Err(AbiError::Truncated),
            };
        }
        Err(other) => return Err(other),
    };
    if raw.request_id == 0 {
        return Err(AbiError::ZeroRequestId);
    }
    let Ok((request, payload)) = HdxRequestHeader::decode_packet(packet) else {
        return Ok(completion(&raw, HDX_STATUS_INVALID_REQUEST, 0, 0).encode_packet(&[]));
    };
    let Some(backend) = backend else {
        return Ok(completion(&request, HDX_STATUS_NOT_CONNECTED, 0, 0).encode_packet(&[]));
    };

    match request.opcode {
        HDX_OP_READ => match geometry.validate_range(request.lba, request.block_count) {
            Err(error) => Ok(completion(&request, error.status(), 0, 0).encode_packet(&[])),
            Ok(()) => match backend.read_blocks(request.lba, request.block_count) {
                Ok(data) => {
                    let expected = usize::try_from(request.block_count)
                        .ok()
                        .and_then(|count| count.checked_mul(HDX_SUPPORTED_BLOCK_SIZE as usize));
                    if expected != Some(data.len()) {
                        return Ok(
                            completion(&request, HDX_STATUS_INTERNAL, 0, 0).encode_packet(&[])
                        );
                    }
                    Ok(finish(
                        &request,
                        completion(&request, HDX_STATUS_SUCCESS, request.block_count, 0),
                        &data,
                    ))
                }
                Err(error) => Ok(completion(&request, error.status(), 0, 0).encode_packet(&[])),
            },
        },
        HDX_OP_WRITE => {
            if geometry.read_only {
                return Ok(completion(&request, HDX_STATUS_UNSUPPORTED, 0, 0).encode_packet(&[]));
            }
            if let Err(error) = geometry.validate_range(request.lba, request.block_count) {
                return Ok(completion(&request, error.status(), 0, 0).encode_packet(&[]));
            }
            let fua = request.flags & HDX_REQ_FLAG_FUA != 0;
            match backend.write_blocks(request.lba, request.block_count, payload, fua) {
                Ok(()) => Ok(
                    completion(&request, HDX_STATUS_SUCCESS, request.block_count, 0)
                        .encode_packet(&[]),
                ),
                Err(error) => Ok(completion(&request, error.status(), 0, 0).encode_packet(&[])),
            }
        }
        HDX_OP_FLUSH => match backend.flush() {
            Ok(sequence) => {
                Ok(completion(&request, HDX_STATUS_SUCCESS, 0, sequence).encode_packet(&[]))
            }
            Err(error) => Ok(completion(&request, error.status(), 0, 0).encode_packet(&[])),
        },
        HDX_OP_UNMAP => {
            if !geometry.trim_allowed {
                return Ok(completion(&request, HDX_STATUS_UNSUPPORTED, 0, 0).encode_packet(&[]));
            }
            if let Err(error) = geometry.validate_range(request.lba, request.block_count) {
                return Ok(completion(&request, error.status(), 0, 0).encode_packet(&[]));
            }
            match backend.unmap(request.lba, request.block_count) {
                Ok(()) => Ok(
                    completion(&request, HDX_STATUS_SUCCESS, request.block_count, 0)
                        .encode_packet(&[]),
                ),
                Err(error) => Ok(completion(&request, error.status(), 0, 0).encode_packet(&[])),
            }
        }
        _ => Ok(completion(&request, HDX_STATUS_INVALID_REQUEST, 0, 0).encode_packet(&[])),
    }
}

/// Recovers a nonzero request ID and optional LBA from a truncated packet so
/// the caller can synthesize an `INVALID_REQUEST` completion instead of
/// leaving the driver's delivered slot pending until reset.
fn salvage_request_header(packet: &[u8]) -> Option<(u32, u64)> {
    let id_bytes: [u8; 4] = packet.get(12..16)?.try_into().ok()?;
    let request_id = u32::from_le_bytes(id_bytes);
    if request_id == 0 {
        return None;
    }
    let lba = packet
        .get(24..32)
        .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok())
        .map(u64::from_le_bytes)
        .unwrap_or(0);
    Some((request_id, lba))
}

/// Builds a request packet for tests and diagnostics.
#[must_use]
pub fn build_request_packet(
    request_id: u32,
    opcode: u32,
    flags: u32,
    lba: u64,
    block_count: u32,
    payload: &[u8],
) -> Vec<u8> {
    let header = HdxRequestHeader {
        abi_version: HDX_ABI_VERSION,
        header_size: HDX_PACKET_HEADER_SIZE as u32,
        total_size: (HDX_PACKET_HEADER_SIZE + payload.len()) as u32,
        request_id,
        opcode,
        flags,
        lba,
        block_count,
        block_size: if opcode == HDX_OP_FLUSH {
            0
        } else {
            HDX_SUPPORTED_BLOCK_SIZE
        },
        payload_len: payload.len() as u32,
        reserved0: 0,
        reserved1: 0,
        reserved2: 0,
    };
    header.encode_packet(payload)
}

/// Returns true when a decoded completion reports success.
#[must_use]
pub fn completion_succeeded(packet: &[u8]) -> bool {
    HdxCompletionHeader::decode_packet(packet)
        .map(|(header, _)| header.status == HDX_STATUS_SUCCESS)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use hyperdrive_windows_abi::{HdxDeviceConfig, HDX_REQ_FLAG_FUA as FUA};

    #[derive(Default)]
    struct MockBackend {
        blocks: std::collections::BTreeMap<u64, Vec<u8>>,
        last_fua: Option<bool>,
        flushed: u64,
        unmapped: Vec<(u64, u32)>,
        next_error: Option<BackendError>,
    }

    impl MockBackend {
        fn take_error(&mut self) -> Result<(), BackendError> {
            match self.next_error.take() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
    }

    impl BlockBackend for MockBackend {
        fn read_blocks(&mut self, lba: u64, block_count: u32) -> Result<Vec<u8>, BackendError> {
            self.take_error()?;
            let mut data =
                Vec::with_capacity(block_count as usize * HDX_SUPPORTED_BLOCK_SIZE as usize);
            for index in 0..u64::from(block_count) {
                data.extend_from_slice(
                    self.blocks
                        .get(&(lba + index))
                        .map(Vec::as_slice)
                        .unwrap_or(&[0u8; HDX_SUPPORTED_BLOCK_SIZE as usize]),
                );
            }
            Ok(data)
        }

        fn write_blocks(
            &mut self,
            lba: u64,
            block_count: u32,
            data: &[u8],
            fua: bool,
        ) -> Result<(), BackendError> {
            self.take_error()?;
            self.last_fua = Some(fua);
            for index in 0..block_count {
                let start = index as usize * HDX_SUPPORTED_BLOCK_SIZE as usize;
                self.blocks.insert(
                    lba + u64::from(index),
                    data[start..start + HDX_SUPPORTED_BLOCK_SIZE as usize].to_vec(),
                );
            }
            Ok(())
        }

        fn flush(&mut self) -> Result<u64, BackendError> {
            self.take_error()?;
            self.flushed += 1;
            Ok(7)
        }

        fn unmap(&mut self, lba: u64, block_count: u32) -> Result<(), BackendError> {
            self.take_error()?;
            self.unmapped.push((lba, block_count));
            Ok(())
        }
    }

    fn geometry() -> BridgeGeometry {
        BridgeGeometry {
            block_size: HDX_SUPPORTED_BLOCK_SIZE,
            total_blocks: 16,
            read_only: false,
            trim_allowed: true,
        }
    }

    fn completion_of(packet: &[u8]) -> (HdxCompletionHeader, Vec<u8>) {
        let (header, payload) = HdxCompletionHeader::decode_packet(packet).unwrap();
        (header, payload.to_vec())
    }

    #[test]
    fn write_with_fua_then_read_roundtrips_through_mock_backend() {
        let mut backend = MockBackend::default();
        let data: Vec<u8> = (0..8192).map(|index| (index % 251) as u8).collect();
        let write = build_request_packet(1, HDX_OP_WRITE, FUA, 3, 2, &data);
        let reply = process_request_packet(Some(&mut backend), &geometry(), &write).unwrap();
        let (header, payload) = completion_of(&reply);
        assert_eq!(header.status, HDX_STATUS_SUCCESS);
        assert_eq!(header.block_count, 2);
        assert_eq!(header.request_id, 1);
        assert!(payload.is_empty());
        assert_eq!(backend.last_fua, Some(true));

        let read = build_request_packet(2, HDX_OP_READ, 0, 3, 2, &[]);
        let reply = process_request_packet(Some(&mut backend), &geometry(), &read).unwrap();
        let (header, payload) = completion_of(&reply);
        assert_eq!(header.status, HDX_STATUS_SUCCESS);
        assert_eq!(header.block_count, 2);
        assert_eq!(payload, data);
    }

    #[test]
    fn flush_and_unmap_report_expected_completion_fields() {
        let mut backend = MockBackend::default();
        let flush = build_request_packet(3, HDX_OP_FLUSH, 0, 0, 0, &[]);
        let reply = process_request_packet(Some(&mut backend), &geometry(), &flush).unwrap();
        let (header, payload) = completion_of(&reply);
        assert_eq!(header.status, HDX_STATUS_SUCCESS);
        assert_eq!(header.committed_sequence, 7);
        assert!(payload.is_empty());

        let unmap = build_request_packet(4, HDX_OP_UNMAP, 0, 2, 3, &[]);
        let reply = process_request_packet(Some(&mut backend), &geometry(), &unmap).unwrap();
        let (header, _) = completion_of(&reply);
        assert_eq!(header.status, HDX_STATUS_SUCCESS);
        assert_eq!(header.block_count, 3);
        assert_eq!(backend.unmapped, vec![(2, 3)]);

        let mut no_trim = geometry();
        no_trim.trim_allowed = false;
        let reply = process_request_packet(Some(&mut backend), &no_trim, &unmap).unwrap();
        let (header, _) = completion_of(&reply);
        assert_eq!(header.status, HDX_STATUS_UNSUPPORTED);
    }

    #[test]
    fn disconnected_range_readonly_and_backend_errors_map_to_statuses() {
        let read = build_request_packet(10, HDX_OP_READ, 0, 0, 1, &[]);
        let reply = process_request_packet(None, &geometry(), &read).unwrap();
        let (header, _) = completion_of(&reply);
        assert_eq!(header.status, HDX_STATUS_NOT_CONNECTED);

        let mut backend = MockBackend::default();
        let out_of_range = build_request_packet(11, HDX_OP_READ, 0, 16, 1, &[]);
        let reply = process_request_packet(Some(&mut backend), &geometry(), &out_of_range).unwrap();
        assert_eq!(completion_of(&reply).0.status, HDX_STATUS_OUT_OF_RANGE);

        let mut read_only = geometry();
        read_only.read_only = true;
        let write = build_request_packet(12, HDX_OP_WRITE, 0, 0, 1, &[0u8; 4096]);
        let reply = process_request_packet(Some(&mut backend), &read_only, &write).unwrap();
        assert_eq!(completion_of(&reply).0.status, HDX_STATUS_UNSUPPORTED);

        for (error, status) in [
            (BackendError::Timeout, HDX_STATUS_TIMEOUT),
            (BackendError::Io("boom".to_owned()), HDX_STATUS_IO_ERROR),
            (BackendError::Busy, HDX_STATUS_BUSY),
            (BackendError::Cancelled, HDX_STATUS_CANCELLED),
            (BackendError::Internal, HDX_STATUS_INTERNAL),
        ] {
            backend.next_error = Some(error);
            let reply = process_request_packet(Some(&mut backend), &geometry(), &read).unwrap();
            assert_eq!(completion_of(&reply).0.status, status);
        }
    }

    #[test]
    fn malformed_requests_are_rejected_without_crashing() {
        let mut backend = MockBackend::default();
        let truncated = [0u8; 12];
        assert_eq!(
            process_request_packet(Some(&mut backend), &geometry(), &truncated),
            Err(AbiError::Truncated)
        );

        // A truncated packet that still exposes a nonzero request ID yields an
        // INVALID_REQUEST completion so the driver's delivered slot resolves.
        let mut salvaged = vec![0u8; 20];
        salvaged[12..16].copy_from_slice(&21u32.to_le_bytes());
        let reply = process_request_packet(Some(&mut backend), &geometry(), &salvaged).unwrap();
        let (header, payload) = completion_of(&reply);
        assert_eq!(header.request_id, 21);
        assert_eq!(header.status, HDX_STATUS_INVALID_REQUEST);
        assert_eq!(header.lba, 0);
        assert!(payload.is_empty());

        let mut with_lba = vec![0u8; 40];
        with_lba[12..16].copy_from_slice(&22u32.to_le_bytes());
        with_lba[24..32].copy_from_slice(&0x1234_5678u64.to_le_bytes());
        let reply = process_request_packet(None, &geometry(), &with_lba).unwrap();
        let (header, _) = completion_of(&reply);
        assert_eq!(header.request_id, 22);
        assert_eq!(header.status, HDX_STATUS_INVALID_REQUEST);
        assert_eq!(header.lba, 0x1234_5678);

        let mut zero_id = build_request_packet(0, HDX_OP_FLUSH, 0, 0, 0, &[]);
        assert_eq!(
            process_request_packet(Some(&mut backend), &geometry(), &zero_id),
            Err(AbiError::ZeroRequestId)
        );

        // Valid header with a non-zero ID but an invalid opcode must produce an
        // INVALID_REQUEST completion so the driver can fail the SRB.
        zero_id[12..16].copy_from_slice(&9u32.to_le_bytes());
        zero_id[16..20].copy_from_slice(&99u32.to_le_bytes());
        let reply = process_request_packet(Some(&mut backend), &geometry(), &zero_id).unwrap();
        let (header, _) = completion_of(&reply);
        assert_eq!(header.request_id, 9);
        assert_eq!(header.status, HDX_STATUS_INVALID_REQUEST);

        // Fixed device configuration still validates and encodes to 112 bytes.
        let config =
            HdxDeviceConfig::new(16, false, b"HyperDrive", b"X Virtual Disk", b"HDX-TEST").unwrap();
        assert_eq!(HdxDeviceConfig::decode(&config.encode()).unwrap(), config);
    }
}
