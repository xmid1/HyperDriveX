//! Sans-I/O HDP v1 session state machine.
//!
//! The state machine validates session identity, sequence numbers, negotiated
//! limits, duplicate requests, and framing policy. It never performs I/O, reads a
//! clock, or executes storage operations. Callers supply monotonic milliseconds,
//! cryptographically random session IDs, nonces, challenges, and responses to
//! storage requests.
//!
//! The baseline v1 profile relies on transport authentication (mutual TLS 1.3).
//! PARTIAL fragmentation is reassembled with strict fragment/byte/time bounds.
//! An optional proposed AUTH profile (HMAC-SHA-256 over a domain-separated
//! HELLO/AUTH transcript, with a pairing key or TLS exporter value) is
//! implemented but has not been independently reviewed.

use std::fmt;

use sha2::{Digest, Sha256};

use crate::error::{invalid, ProtocolError};
use crate::payload::{
    severity, BlockDeallocate, BlockDeallocateResponse, BlockRead, BlockReadResponse, BlockWrite,
    BlockWriteResponse, CancelAck, Capacity, DeviceInfoResponse, ErrorPayload, Flush,
    FlushResponse, HeartbeatAck, RecoveryStatus, SessionCloseAck, SessionResetAck,
    SESSION_FLAG_ALLOW_TRIM, SESSION_FLAG_READ_ONLY, SESSION_FLAG_RECOVERY,
};
use crate::{
    MessageType, MAX_BLOCK_SIZE, MAX_PAYLOAD_LEN, MAX_REQUEST_BLOCKS, MIN_BLOCK_SIZE,
    MIN_NEGOTIATED_PAYLOAD,
};

mod auth;
mod client;
mod fragment;
mod server;

pub use auth::{
    ClientAuth, ServerAuth, AUTH_FEATURE_MASK, AUTH_TLS_EXPORTER_LABEL,
    FEATURE_AUTH_PAIRING_HMAC_SHA256, FEATURE_AUTH_TLS_EXPORTER,
};
pub use client::{ClientConfig, ClientEvent, ClientOutput, ClientSession};
pub use fragment::{FRAGMENT_TIMEOUT_MS, MAX_FRAGMENTED_PAYLOAD_BYTES, MAX_FRAGMENT_COUNT};
pub use server::{ServerConfig, ServerEvent, ServerOutput, ServerSession};

/// HELLO_ACK status: negotiation succeeded.
pub const HELLO_STATUS_OK: u16 = 0;
/// HELLO_ACK status: no common protocol version.
pub const HELLO_STATUS_UNSUPPORTED_VERSION: u16 = 1;
/// HELLO_ACK status: the peer's payload limit cannot carry a block operation.
pub const HELLO_STATUS_PAYLOAD_TOO_SMALL: u16 = 2;

/// Disconnect/session-close reason: no more specific reason.
pub const REASON_UNSPECIFIED: u32 = 0;
/// Disconnect reason: the server idle timeout expired.
pub const REASON_IDLE_TIMEOUT: u32 = 1;
/// Disconnect reason: local protocol failure.
pub const REASON_PROTOCOL_ERROR: u32 = 2;
/// Disconnect reason: deliberate session close.
pub const REASON_SESSION_CLOSED: u32 = 3;
/// Disconnect reason: transport association was lost.
pub const REASON_TRANSPORT_LOST: u32 = 4;

/// Maximum number of in-flight operations a peer may negotiate.
pub const MAX_NEGOTIATED_INFLIGHT: u32 = 4096;

const SESSION_FLAGS_ALLOWED: u32 =
    SESSION_FLAG_READ_ONLY | SESSION_FLAG_ALLOW_TRIM | SESSION_FLAG_RECOVERY;

/// Session lifecycle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    /// Not started.
    New,
    /// Client sent HELLO and is waiting for HELLO_ACK.
    HelloSent,
    /// Server accepted HELLO and is waiting for SESSION_OPEN.
    HelloReceived,
    /// Client accepted HELLO_ACK and is waiting for AUTH_CHALLENGE.
    AuthPending,
    /// Server sent AUTH_CHALLENGE and is waiting for AUTH_RESPONSE.
    AuthSent,
    /// Client sent SESSION_OPEN and is waiting for SESSION_OPEN_ACK.
    OpenSent,
    /// Session established; storage operations are permitted.
    Active,
    /// Transport association was lost; no new I/O is permitted.
    Suspended,
    /// Client sent SESSION_RESET and is waiting for SESSION_RESET_ACK.
    ResetSent,
    /// Local close was sent and is waiting for an acknowledgment.
    CloseSent,
    /// Session ended normally.
    Closed,
    /// Session ended with an unrecoverable protocol or policy failure.
    Failed,
}

impl SessionState {
    /// True when no more state transitions are possible.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Closed | Self::Failed)
    }
}

impl fmt::Display for SessionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::New => "NEW",
            Self::HelloSent => "HELLO_SENT",
            Self::HelloReceived => "HELLO_RECEIVED",
            Self::AuthPending => "AUTH_PENDING",
            Self::AuthSent => "AUTH_SENT",
            Self::OpenSent => "OPEN_SENT",
            Self::Active => "ACTIVE",
            Self::Suspended => "SUSPENDED",
            Self::ResetSent => "RESET_SENT",
            Self::CloseSent => "CLOSE_SENT",
            Self::Closed => "CLOSED",
            Self::Failed => "FAILED",
        };
        f.write_str(name)
    }
}

/// Why a client session stopped issuing I/O.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuspendReason {
    /// The transport association was lost.
    TransportLost,
    /// A heartbeat was not acknowledged before its deadline.
    HeartbeatTimeout,
}

impl fmt::Display for SuspendReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TransportLost => f.write_str("transport lost"),
            Self::HeartbeatTimeout => f.write_str("heartbeat timeout"),
        }
    }
}

/// A sequence number observation that should be recorded as a health event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SequenceAnomaly {
    /// The sequence number expected for this direction.
    pub expected: u64,
    /// The sequence number actually received.
    pub received: u64,
}

/// Monotonic-millisecond timing configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// HELLO, SESSION_OPEN, SESSION_CLOSE, and SESSION_RESET timeout.
    pub handshake_ms: u64,
    /// AUTH_CHALLENGE/AUTH_RESPONSE timeout.
    pub auth_ms: u64,
    /// BLOCK_READ/BLOCK_WRITE/query timeout.
    pub io_ms: u64,
    /// FLUSH timeout.
    pub flush_ms: u64,
    /// Base delay before an automatic retransmission.
    pub retry_base_ms: u64,
    /// Maximum automatic retransmissions per request.
    pub max_retries: u8,
    /// Heartbeat interval; zero disables client heartbeats.
    pub heartbeat_interval_ms: u64,
    /// Heartbeat acknowledgment deadline.
    pub heartbeat_timeout_ms: u64,
    /// Server idle-session expiration; zero disables it.
    pub idle_session_ms: u64,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            handshake_ms: 5_000,
            auth_ms: 10_000,
            io_ms: 30_000,
            flush_ms: 60_000,
            retry_base_ms: 500,
            max_retries: 3,
            heartbeat_interval_ms: 2_000,
            heartbeat_timeout_ms: 10_000,
            idle_session_ms: 15 * 60 * 1_000,
        }
    }
}

impl Timeouts {
    pub(crate) fn validate(&self) -> Result<(), SessionError> {
        if self.handshake_ms == 0 || self.auth_ms == 0 || self.io_ms == 0 || self.flush_ms == 0 {
            return Err(SessionError::InvalidConfiguration(
                "operation timeouts must be nonzero",
            ));
        }
        if self.max_retries > 10 {
            return Err(SessionError::InvalidConfiguration(
                "max_retries must be at most 10",
            ));
        }
        if self.heartbeat_interval_ms == 0 && self.heartbeat_timeout_ms != 0 {
            return Err(SessionError::InvalidConfiguration(
                "heartbeat timeout requires a heartbeat interval",
            ));
        }
        if self.heartbeat_interval_ms != 0 && self.heartbeat_timeout_ms == 0 {
            return Err(SessionError::InvalidConfiguration(
                "heartbeat interval requires a heartbeat timeout",
            ));
        }
        if self.heartbeat_interval_ms != 0 && self.heartbeat_timeout_ms < self.heartbeat_interval_ms
        {
            return Err(SessionError::InvalidConfiguration(
                "heartbeat timeout must be at least the interval",
            ));
        }
        Ok(())
    }
}

/// Limits negotiated by SESSION_OPEN_ACK.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionLimits {
    pub max_payload: u32,
    pub max_inflight: u32,
    pub max_request_blocks: u32,
    pub block_size: u32,
    pub session_flags: u32,
}

impl SessionLimits {
    pub(crate) fn validate(&self) -> Result<(), SessionError> {
        if !(MIN_NEGOTIATED_PAYLOAD..=MAX_PAYLOAD_LEN).contains(&self.max_payload) {
            return Err(SessionError::Protocol(invalid(
                "max_payload",
                "outside the negotiated payload range",
            )));
        }
        if self.max_inflight == 0 || self.max_inflight > MAX_NEGOTIATED_INFLIGHT {
            return Err(SessionError::Protocol(invalid(
                "max_inflight",
                "outside 1..=4096",
            )));
        }
        if self.max_request_blocks == 0 || self.max_request_blocks > MAX_REQUEST_BLOCKS {
            return Err(SessionError::Protocol(invalid(
                "max_request_blocks",
                "outside 1..=MAX_REQUEST_BLOCKS",
            )));
        }
        if !(MIN_BLOCK_SIZE..=MAX_BLOCK_SIZE).contains(&self.block_size)
            || !self.block_size.is_power_of_two()
        {
            return Err(SessionError::Protocol(invalid(
                "block_size",
                "must be a power of two in 512..=65536",
            )));
        }
        validate_session_flags(self.session_flags)?;
        Ok(())
    }

    /// Number of bytes a complete block operation must carry.
    #[must_use]
    pub fn byte_len(&self, block_count: u32) -> Option<usize> {
        usize::try_from(block_count)
            .ok()?
            .checked_mul(self.block_size as usize)
    }
}

/// A typed HDP response payload, including ERROR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResponsePayload {
    DeviceInfo(DeviceInfoResponse),
    Capacity(Capacity),
    BlockRead(BlockReadResponse),
    BlockWrite(BlockWriteResponse),
    BlockDeallocate(BlockDeallocateResponse),
    Flush(FlushResponse),
    Heartbeat(HeartbeatAck),
    Cancel(CancelAck),
    SessionClose(SessionCloseAck),
    SessionReset(SessionResetAck),
    RecoveryStatus(RecoveryStatus),
    Error(ErrorPayload),
}

impl ResponsePayload {
    /// Wire message type for this payload.
    #[must_use]
    pub const fn message_type(&self) -> MessageType {
        match self {
            Self::DeviceInfo(_) => MessageType::DeviceInfoResponse,
            Self::Capacity(_) => MessageType::Capacity,
            Self::BlockRead(_) => MessageType::BlockReadResponse,
            Self::BlockWrite(_) => MessageType::BlockWriteResponse,
            Self::BlockDeallocate(_) => MessageType::BlockDeallocateResponse,
            Self::Flush(_) => MessageType::FlushResponse,
            Self::Heartbeat(_) => MessageType::HeartbeatAck,
            Self::Cancel(_) => MessageType::CancelAck,
            Self::SessionClose(_) => MessageType::SessionCloseAck,
            Self::SessionReset(_) => MessageType::SessionResetAck,
            Self::RecoveryStatus(_) => MessageType::RecoveryStatus,
            Self::Error(_) => MessageType::Error,
        }
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>, SessionError> {
        match self {
            Self::DeviceInfo(value) => value.encode(),
            Self::Capacity(value) => value.encode(),
            Self::BlockRead(value) => value.encode(),
            Self::BlockWrite(value) => value.encode(),
            Self::BlockDeallocate(value) => value.encode(),
            Self::Flush(value) => value.encode(),
            Self::Heartbeat(value) => value.encode(),
            Self::Cancel(value) => value.encode(),
            Self::SessionClose(value) => value.encode(),
            Self::SessionReset(value) => value.encode(),
            Self::RecoveryStatus(value) => value.encode(),
            Self::Error(value) => value.encode(),
        }
        .map_err(SessionError::Protocol)
    }
}

/// A storage-facing request delivered by the server session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerRequest {
    DeviceInfo,
    GetCapacity,
    BlockRead(BlockRead),
    BlockWrite(BlockWrite),
    BlockDeallocate(BlockDeallocate),
    Flush(Flush),
    RecoveryQuery,
}

impl ServerRequest {
    pub(crate) const fn message_type(&self) -> MessageType {
        match self {
            Self::DeviceInfo => MessageType::DeviceInfo,
            Self::GetCapacity => MessageType::GetCapacity,
            Self::BlockRead(_) => MessageType::BlockRead,
            Self::BlockWrite(_) => MessageType::BlockWrite,
            Self::BlockDeallocate(_) => MessageType::BlockDeallocate,
            Self::Flush(_) => MessageType::Flush,
            Self::RecoveryQuery => MessageType::RecoveryQuery,
        }
    }
}

/// Session-layer failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionError {
    Protocol(ProtocolError),
    InvalidConfiguration(&'static str),
    InvalidState {
        state: SessionState,
        action: &'static str,
    },
    UnexpectedMessage {
        expected: MessageType,
        actual: MessageType,
    },
    UnexpectedRequestId {
        expected: u64,
        actual: u64,
    },
    UnexpectedSessionId {
        expected: u64,
        actual: u64,
    },
    ZeroRequestId,
    ZeroSequence,
    SequenceOverflow,
    RequestIdConflict {
        request_id: u64,
    },
    UnknownRequest {
        request_id: u64,
    },
    RequestCancelled {
        request_id: u64,
    },
    ResponseTypeMismatch {
        request_id: u64,
        expected: MessageType,
        actual: MessageType,
    },
    LimitExceeded {
        field: &'static str,
        value: u64,
        max: u64,
    },
    PayloadMismatch(&'static str),
    Backpressure,
    OutstandingRequests {
        count: usize,
    },
    ReadOnly,
    TrimNotAllowed,
    AuthenticationRequired,
    AuthenticationFailed(&'static str),
    UnsupportedFeature(&'static str),
    FragmentMismatch(&'static str),
    FragmentLimitExceeded(&'static str),
    ResetNotReconcilable {
        client: u64,
        server: u64,
    },
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protocol(error) => write!(f, "protocol error: {error}"),
            Self::InvalidConfiguration(reason) => write!(f, "invalid configuration: {reason}"),
            Self::InvalidState { state, action } => {
                write!(f, "cannot {action} while session is {state}")
            }
            Self::UnexpectedMessage { expected, actual } => {
                write!(f, "unexpected message: expected {expected}, got {actual}")
            }
            Self::UnexpectedRequestId { expected, actual } => {
                write!(f, "unexpected request id: expected {expected}, got {actual}")
            }
            Self::UnexpectedSessionId { expected, actual } => {
                write!(f, "unexpected session id: expected {expected}, got {actual}")
            }
            Self::ZeroRequestId => f.write_str("request id must be nonzero"),
            Self::ZeroSequence => f.write_str("sequence number must start at 1"),
            Self::SequenceOverflow => f.write_str("sequence number overflow"),
            Self::RequestIdConflict { request_id } => {
                write!(f, "request id {request_id} was reused with different content")
            }
            Self::UnknownRequest { request_id } => {
                write!(f, "request {request_id} is not pending")
            }
            Self::RequestCancelled { request_id } => {
                write!(f, "request {request_id} was cancelled")
            }
            Self::ResponseTypeMismatch {
                request_id,
                expected,
                actual,
            } => write!(
                f,
                "request {request_id} expected response {expected}, got {actual}"
            ),
            Self::LimitExceeded { field, value, max } => {
                write!(f, "{field} value {value} exceeds limit {max}")
            }
            Self::PayloadMismatch(reason) => write!(f, "payload mismatch: {reason}"),
            Self::Backpressure => f.write_str("negotiated in-flight limit reached"),
            Self::OutstandingRequests { count } => {
                write!(f, "{count} request(s) are still outstanding")
            }
            Self::ReadOnly => f.write_str("session is read-only"),
            Self::TrimNotAllowed => f.write_str("TRIM is not allowed in this session"),
            Self::AuthenticationRequired => f.write_str("peer requires HDP AUTH"),
            Self::AuthenticationFailed(reason) => write!(f, "authentication failed: {reason}"),
            Self::UnsupportedFeature(feature) => write!(f, "{feature} is not supported"),
            Self::FragmentMismatch(reason) => write!(f, "invalid PARTIAL sequence: {reason}"),
            Self::FragmentLimitExceeded(reason) => write!(f, "PARTIAL limit exceeded: {reason}"),
            Self::ResetNotReconcilable { client, server } => write!(
                f,
                "session reset cannot reconcile committed sequences: client {client}, server {server}"
            ),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<ProtocolError> for SessionError {
    fn from(value: ProtocolError) -> Self {
        Self::Protocol(value)
    }
}

pub(crate) fn expected_response(request: MessageType) -> Option<MessageType> {
    Some(match request {
        MessageType::Hello => MessageType::HelloAck,
        MessageType::SessionOpen => MessageType::SessionOpenAck,
        MessageType::DeviceInfo => MessageType::DeviceInfoResponse,
        MessageType::GetCapacity => MessageType::Capacity,
        MessageType::BlockRead => MessageType::BlockReadResponse,
        MessageType::BlockWrite => MessageType::BlockWriteResponse,
        MessageType::BlockDeallocate => MessageType::BlockDeallocateResponse,
        MessageType::Flush => MessageType::FlushResponse,
        MessageType::Heartbeat => MessageType::HeartbeatAck,
        MessageType::Cancel => MessageType::CancelAck,
        MessageType::SessionClose => MessageType::SessionCloseAck,
        MessageType::SessionReset => MessageType::SessionResetAck,
        MessageType::RecoveryQuery => MessageType::RecoveryStatus,
        _ => return None,
    })
}

pub(crate) fn request_timeout(request: MessageType, timeouts: &Timeouts) -> u64 {
    match request {
        MessageType::Flush => timeouts.flush_ms,
        MessageType::Hello
        | MessageType::SessionOpen
        | MessageType::SessionReset
        | MessageType::SessionClose => timeouts.handshake_ms,
        _ => timeouts.io_ms,
    }
}

pub(crate) fn payload_fingerprint(message_type: MessageType, payload: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update([message_type.as_u8()]);
    hasher.update(payload);
    hasher.finalize().into()
}

pub(crate) fn validate_session_flags(flags: u32) -> Result<(), SessionError> {
    if flags & !SESSION_FLAGS_ALLOWED != 0 {
        return Err(SessionError::Protocol(invalid(
            "session_flags",
            "contains unknown bits",
        )));
    }
    Ok(())
}

pub(crate) fn retry_delay_ms(request_id: u64, attempt: u8, base_ms: u64) -> u64 {
    if base_ms == 0 {
        return 0;
    }
    let shift = u32::from(attempt.saturating_sub(1)).min(8);
    let nominal = base_ms.saturating_mul(1u64 << shift);
    let jitter_span = (nominal / 4).max(1);
    let mixed = splitmix64(request_id ^ u64::from(attempt));
    nominal
        .saturating_sub(jitter_span)
        .saturating_add(mixed % (jitter_span + 1))
}

fn splitmix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

pub(crate) fn add_ms(now_ms: u64, duration_ms: u64) -> u64 {
    now_ms.saturating_add(duration_ms)
}

pub(crate) fn error_payload(
    code: u32,
    retry_after_ms: u32,
    detail: u32,
    message: &'static str,
) -> ErrorPayload {
    ErrorPayload {
        code,
        severity: severity_for(code),
        retry_after_ms,
        detail,
        message: message.to_owned(),
    }
}

pub(crate) fn severity_for(code: u32) -> u16 {
    use crate::payload::codes;
    match code {
        codes::NOT_READY | codes::BUSY | codes::TIMEOUT | codes::TRANSPORT_ERROR => {
            severity::TRANSIENT
        }
        codes::IO_ERROR | codes::INTEGRITY_ERROR | codes::INTERNAL => severity::FATAL,
        _ => severity::RECOVERABLE,
    }
}

pub(crate) fn observe_sequence(
    expected: &mut u64,
    received: u64,
) -> Result<Option<SequenceAnomaly>, SessionError> {
    if received == 0 {
        return Err(SessionError::ZeroSequence);
    }
    if received == *expected {
        *expected = received
            .checked_add(1)
            .ok_or(SessionError::SequenceOverflow)?;
        return Ok(None);
    }
    if received < *expected {
        return Ok(Some(SequenceAnomaly {
            expected: *expected,
            received,
        }));
    }
    let anomaly = SequenceAnomaly {
        expected: *expected,
        received,
    };
    *expected = received
        .checked_add(1)
        .ok_or(SessionError::SequenceOverflow)?;
    Ok(Some(anomaly))
}
