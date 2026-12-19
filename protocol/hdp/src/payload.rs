//! Typed HDP v1 message payloads.
//!
//! Every decoder is strict: unknown flags, nonzero reserved fields, invalid
//! lengths, and trailing bytes are rejected. Decoding never trusts a length
//! before checking it against the remaining bounds of the input buffer.

use crate::error::{invalid, ProtocolError};
use crate::{
    MAX_BLOCK_SIZE, MAX_PAYLOAD_LEN, MAX_REQUEST_BLOCKS, MIN_BLOCK_SIZE, MIN_NEGOTIATED_PAYLOAD,
    PROTOCOL_VERSION,
};

/// Maximum length of a device, session, or computer name carried in HDP.
pub const MAX_NAME_LEN: usize = 256;

/// Maximum length of a DEVICE_INFO string (vendor, model, serial, firmware).
pub const MAX_DEVICE_STRING_LEN: usize = 128;

/// Maximum length of a diagnostic message in an ERROR payload.
pub const MAX_ERROR_MESSAGE_LEN: usize = 512;

/// Maximum block data carried in one block operation frame.
pub const MAX_BLOCK_DATA_LEN: usize = MAX_PAYLOAD_LEN as usize - 64;

/// Requested/negotiated session is read-only.
pub const SESSION_FLAG_READ_ONLY: u32 = 0x0001;
/// Deallocate (TRIM) is permitted.
pub const SESSION_FLAG_ALLOW_TRIM: u32 = 0x0002;
/// Session is being opened for recovery inspection.
pub const SESSION_FLAG_RECOVERY: u32 = 0x0004;

const SESSION_FLAGS_ALLOWED: u32 =
    SESSION_FLAG_READ_ONLY | SESSION_FLAG_ALLOW_TRIM | SESSION_FLAG_RECOVERY;

/// Device supports BLOCK_DEALLOCATE.
pub const CAPABILITY_TRIM: u32 = 0x0001;
/// Device supports durable FLUSH.
pub const CAPABILITY_FLUSH: u32 = 0x0002;
/// Device is currently read-only.
pub const CAPABILITY_READ_ONLY: u32 = 0x0004;
/// Device data is encrypted at rest.
pub const CAPABILITY_ENCRYPTED_AT_REST: u32 = 0x0008;
/// Device uses a write journal.
pub const CAPABILITY_JOURNALING: u32 = 0x0010;

const CAPABILITIES_ALLOWED: u32 = CAPABILITY_TRIM
    | CAPABILITY_FLUSH
    | CAPABILITY_READ_ONLY
    | CAPABILITY_ENCRYPTED_AT_REST
    | CAPABILITY_JOURNALING;

/// Read hint: access is expected to be sequential.
pub const READ_FLAG_SEQUENTIAL: u32 = 0x0001;
/// Read hint: latency-sensitive request.
pub const READ_FLAG_URGENT: u32 = 0x0002;
const READ_FLAGS_ALLOWED: u32 = READ_FLAG_SEQUENTIAL | READ_FLAG_URGENT;

/// Write must be durable before the response is sent.
pub const WRITE_FLAG_FUA: u32 = 0x0001;
/// Write hint: access is expected to be sequential.
pub const WRITE_FLAG_SEQUENTIAL: u32 = 0x0002;
/// Write hint: latency-sensitive request.
pub const WRITE_FLAG_URGENT: u32 = 0x0004;
const WRITE_FLAGS_ALLOWED: u32 = WRITE_FLAG_FUA | WRITE_FLAG_SEQUENTIAL | WRITE_FLAG_URGENT;

/// Server reports degraded performance.
pub const HEALTH_DEGRADED: u32 = 0x0001;
/// Server is replaying its journal.
pub const HEALTH_RECOVERY: u32 = 0x0002;
/// Server is read-only.
pub const HEALTH_READ_ONLY: u32 = 0x0004;
/// Server journal is under pressure.
pub const HEALTH_JOURNAL_PRESSURE: u32 = 0x0008;
const HEALTH_FLAGS_ALLOWED: u32 =
    HEALTH_DEGRADED | HEALTH_RECOVERY | HEALTH_READ_ONLY | HEALTH_JOURNAL_PRESSURE;

/// Authentication method: HMAC-SHA-256 over the pairing key and handshake data.
pub const AUTH_METHOD_PAIRING_HMAC_SHA256: u8 = 1;
/// Authentication method: TLS exporter channel binding.
pub const AUTH_METHOD_TLS_EXPORTER: u8 = 2;

/// Recovery state: no recovery work pending.
pub const RECOVERY_STATE_CLEAN: u32 = 0;
/// Recovery state: journal replay is required.
pub const RECOVERY_STATE_REQUIRED: u32 = 1;
/// Recovery state: replay is in progress.
pub const RECOVERY_STATE_RUNNING: u32 = 2;
/// Recovery state: replay completed successfully.
pub const RECOVERY_STATE_COMPLETE: u32 = 3;

/// Operation completed successfully.
pub const STATUS_OK: u32 = 0;

/// HDP application error codes.
pub mod codes {
    pub const INVALID_REQUEST: u32 = 100;
    pub const UNSUPPORTED_VERSION: u32 = 101;
    pub const UNSUPPORTED_MESSAGE: u32 = 102;
    pub const MALFORMED_PAYLOAD: u32 = 103;
    pub const INVALID_LBA: u32 = 104;
    pub const OUT_OF_RANGE: u32 = 105;
    pub const READ_ONLY: u32 = 106;
    pub const UNAUTHENTICATED: u32 = 120;
    pub const FORBIDDEN: u32 = 121;
    pub const SESSION_EXPIRED: u32 = 122;
    pub const NOT_READY: u32 = 140;
    pub const BUSY: u32 = 141;
    pub const CANCELLED: u32 = 142;
    pub const TIMEOUT: u32 = 143;
    pub const IO_ERROR: u32 = 160;
    pub const INTEGRITY_ERROR: u32 = 161;
    pub const JOURNAL_FULL: u32 = 162;
    pub const CAPACITY_EXCEEDED: u32 = 163;
    pub const TRANSPORT_ERROR: u32 = 164;
    pub const INTERNAL: u32 = 180;
}

/// Severity classes carried by ERROR frames.
pub mod severity {
    pub const INFO: u16 = 1;
    pub const RECOVERABLE: u16 = 2;
    pub const TRANSIENT: u16 = 3;
    pub const FATAL: u16 = 4;
}

/// True when an error is transient. This does not by itself make a
/// non-idempotent operation safe to retry; duplicate protection is still
/// required for writes.
#[must_use]
pub fn is_transient_error(code: u32) -> bool {
    matches!(
        code,
        codes::NOT_READY | codes::BUSY | codes::TIMEOUT | codes::TRANSPORT_ERROR
    )
}

/// HELLO request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub min_version: u16,
    pub max_version: u16,
    pub max_payload: u32,
    pub features: u32,
    pub client_nonce: [u8; 16],
    pub device_name: String,
}

impl Hello {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        if self.min_version == 0 || self.max_version < self.min_version {
            return Err(invalid(
                "version_range",
                "min_version must be >= 1 and <= max_version",
            ));
        }
        validate_max_payload(self.max_payload, "max_payload")?;
        let mut out = Vec::with_capacity(46 + self.device_name.len());
        put_u16(&mut out, self.min_version);
        put_u16(&mut out, self.max_version);
        put_u32(&mut out, self.max_payload);
        put_u32(&mut out, self.features);
        out.extend_from_slice(&self.client_nonce);
        out.extend_from_slice(&[0u8; 16]);
        put_name(&mut out, "device_name", &self.device_name)?;
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let min_version = r.u16()?;
        let max_version = r.u16()?;
        let max_payload = r.u32()?;
        let features = r.u32()?;
        let client_nonce = r.array16()?;
        r.zeroes(16)?;
        let device_name = r.name("device_name")?;
        r.finish()?;
        if min_version == 0 || max_version < min_version {
            return Err(invalid(
                "version_range",
                "min_version must be >= 1 and <= max_version",
            ));
        }
        validate_max_payload(max_payload, "max_payload")?;
        Ok(Self {
            min_version,
            max_version,
            max_payload,
            features,
            client_nonce,
            device_name,
        })
    }
}

/// HELLO_ACK response payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelloAck {
    pub selected_version: u16,
    pub status: u16,
    pub server_features: u32,
    pub max_payload: u32,
    pub server_nonce: [u8; 16],
    pub device_name: String,
}

impl HelloAck {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        if self.selected_version != u16::from(PROTOCOL_VERSION) {
            return Err(invalid(
                "selected_version",
                "v1 payload must select version 1",
            ));
        }
        validate_max_payload(self.max_payload, "max_payload")?;
        let mut out = Vec::with_capacity(46 + self.device_name.len());
        put_u16(&mut out, self.selected_version);
        put_u16(&mut out, self.status);
        put_u32(&mut out, self.server_features);
        put_u32(&mut out, self.max_payload);
        out.extend_from_slice(&self.server_nonce);
        out.extend_from_slice(&[0u8; 16]);
        put_name(&mut out, "device_name", &self.device_name)?;
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let selected_version = r.u16()?;
        let status = r.u16()?;
        let server_features = r.u32()?;
        let max_payload = r.u32()?;
        let server_nonce = r.array16()?;
        r.zeroes(16)?;
        let device_name = r.name("device_name")?;
        r.finish()?;
        if selected_version != u16::from(PROTOCOL_VERSION) {
            return Err(invalid(
                "selected_version",
                "v1 payload must select version 1",
            ));
        }
        validate_max_payload(max_payload, "max_payload")?;
        Ok(Self {
            selected_version,
            status,
            server_features,
            max_payload,
            server_nonce,
            device_name,
        })
    }
}

/// AUTH_CHALLENGE payload (server to client).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthChallenge {
    pub method: u8,
    pub challenge: [u8; 32],
}

impl AuthChallenge {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        validate_auth_method(self.method)?;
        let mut out = Vec::with_capacity(33);
        out.push(self.method);
        out.extend_from_slice(&self.challenge);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let method = r.u8()?;
        validate_auth_method(method)?;
        let challenge = r.array32()?;
        r.finish()?;
        Ok(Self { method, challenge })
    }
}

/// AUTH_RESPONSE payload (client to server).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthResponse {
    pub method: u8,
    pub proof: [u8; 32],
}

impl AuthResponse {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        validate_auth_method(self.method)?;
        let mut out = Vec::with_capacity(33);
        out.push(self.method);
        out.extend_from_slice(&self.proof);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let method = r.u8()?;
        validate_auth_method(method)?;
        let proof = r.array32()?;
        r.finish()?;
        Ok(Self { method, proof })
    }
}

/// SESSION_OPEN request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionOpen {
    pub flags: u32,
    pub client_id: u64,
    pub client_name: String,
}

impl SessionOpen {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        validate_known_flags(self.flags, SESSION_FLAGS_ALLOWED, "session flags")?;
        let mut out = Vec::with_capacity(16 + self.client_name.len());
        put_u32(&mut out, self.flags);
        put_u64(&mut out, self.client_id);
        put_name(&mut out, "client_name", &self.client_name)?;
        put_u16(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let flags = r.u32()?;
        let client_id = r.u64()?;
        let client_name = r.name("client_name")?;
        r.zeroes(2)?;
        r.finish()?;
        validate_known_flags(flags, SESSION_FLAGS_ALLOWED, "session flags")?;
        Ok(Self {
            flags,
            client_id,
            client_name,
        })
    }
}

/// SESSION_OPEN_ACK response payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionOpenAck {
    pub status: u32,
    pub session_flags: u32,
    pub assigned_session_id: u64,
    pub max_payload: u32,
    pub max_inflight: u32,
    pub max_request_blocks: u32,
    pub block_size: u32,
}

impl SessionOpenAck {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(32);
        put_u32(&mut out, self.status);
        put_u32(&mut out, self.session_flags);
        put_u64(&mut out, self.assigned_session_id);
        put_u32(&mut out, self.max_payload);
        put_u32(&mut out, self.max_inflight);
        put_u32(&mut out, self.max_request_blocks);
        put_u32(&mut out, self.block_size);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            status: r.u32()?,
            session_flags: r.u32()?,
            assigned_session_id: r.u64()?,
            max_payload: r.u32()?,
            max_inflight: r.u32()?,
            max_request_blocks: r.u32()?,
            block_size: r.u32()?,
        };
        r.finish()?;
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.status != STATUS_OK {
            return Ok(());
        }
        validate_known_flags(self.session_flags, SESSION_FLAGS_ALLOWED, "session flags")?;
        if self.assigned_session_id == 0 {
            return Err(invalid("assigned_session_id", "must be nonzero"));
        }
        validate_max_payload(self.max_payload, "max_payload")?;
        if self.max_inflight == 0 || self.max_inflight > 4096 {
            return Err(invalid("max_inflight", "must be in 1..=4096"));
        }
        if self.max_request_blocks == 0 || self.max_request_blocks > MAX_REQUEST_BLOCKS {
            return Err(invalid(
                "max_request_blocks",
                "must be in 1..=MAX_REQUEST_BLOCKS",
            ));
        }
        validate_block_size(self.block_size)?;
        Ok(())
    }
}

/// DEVICE_INFO_RESPONSE payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfoResponse {
    pub info_version: u16,
    pub block_size: u32,
    pub total_blocks: u64,
    pub max_request_blocks: u32,
    pub capabilities: u32,
    pub read_only: bool,
    pub vendor: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
}

impl DeviceInfoResponse {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(
            40 + self.vendor.len() + self.model.len() + self.serial.len() + self.firmware.len(),
        );
        put_u16(&mut out, self.info_version);
        put_u16(&mut out, 0);
        put_u32(&mut out, self.block_size);
        put_u64(&mut out, self.total_blocks);
        put_u32(&mut out, self.max_request_blocks);
        put_u32(&mut out, self.capabilities);
        out.push(u8::from(self.read_only));
        out.extend_from_slice(&[0u8; 7]);
        put_device_string(&mut out, "vendor", &self.vendor)?;
        put_device_string(&mut out, "model", &self.model)?;
        put_device_string(&mut out, "serial", &self.serial)?;
        put_device_string(&mut out, "firmware", &self.firmware)?;
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let info_version = r.u16()?;
        r.zeroes(2)?;
        let block_size = r.u32()?;
        let total_blocks = r.u64()?;
        let max_request_blocks = r.u32()?;
        let capabilities = r.u32()?;
        let read_only = match r.u8()? {
            0 => false,
            1 => true,
            _ => return Err(invalid("read_only", "must be 0 or 1")),
        };
        r.zeroes(7)?;
        let vendor = r.device_string("vendor")?;
        let model = r.device_string("model")?;
        let serial = r.device_string("serial")?;
        let firmware = r.device_string("firmware")?;
        r.finish()?;
        let value = Self {
            info_version,
            block_size,
            total_blocks,
            max_request_blocks,
            capabilities,
            read_only,
            vendor,
            model,
            serial,
            firmware,
        };
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.info_version != 1 {
            return Err(invalid("info_version", "must be 1"));
        }
        validate_block_size(self.block_size)?;
        if self.total_blocks == 0 {
            return Err(invalid("total_blocks", "must be nonzero"));
        }
        if self.max_request_blocks == 0 || self.max_request_blocks > MAX_REQUEST_BLOCKS {
            return Err(invalid(
                "max_request_blocks",
                "must be in 1..=MAX_REQUEST_BLOCKS",
            ));
        }
        validate_known_flags(self.capabilities, CAPABILITIES_ALLOWED, "capabilities")?;
        validate_device_string("vendor", &self.vendor)?;
        validate_device_string("model", &self.model)?;
        validate_device_string("serial", &self.serial)?;
        validate_device_string("firmware", &self.firmware)?;
        Ok(())
    }
}

/// CAPACITY response payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capacity {
    pub total_blocks: u64,
    pub allocated_blocks: u64,
    pub block_size: u32,
    pub max_request_blocks: u32,
    pub capabilities: u32,
}

impl Capacity {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(32);
        put_u64(&mut out, self.total_blocks);
        put_u64(&mut out, self.allocated_blocks);
        put_u32(&mut out, self.block_size);
        put_u32(&mut out, self.max_request_blocks);
        put_u32(&mut out, self.capabilities);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            total_blocks: r.u64()?,
            allocated_blocks: r.u64()?,
            block_size: r.u32()?,
            max_request_blocks: r.u32()?,
            capabilities: r.u32()?,
        };
        r.zeroes(4)?;
        r.finish()?;
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.total_blocks == 0 {
            return Err(invalid("total_blocks", "must be nonzero"));
        }
        if self.allocated_blocks > self.total_blocks {
            return Err(invalid("allocated_blocks", "must not exceed total_blocks"));
        }
        validate_block_size(self.block_size)?;
        if self.max_request_blocks == 0 || self.max_request_blocks > MAX_REQUEST_BLOCKS {
            return Err(invalid(
                "max_request_blocks",
                "must be in 1..=MAX_REQUEST_BLOCKS",
            ));
        }
        validate_known_flags(self.capabilities, CAPABILITIES_ALLOWED, "capabilities")?;
        Ok(())
    }
}

/// BLOCK_READ request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockRead {
    pub lba: u64,
    pub block_count: u32,
    pub flags: u32,
}

impl BlockRead {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(16);
        put_u64(&mut out, self.lba);
        put_u32(&mut out, self.block_count);
        put_u32(&mut out, self.flags);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            lba: r.u64()?,
            block_count: r.u32()?,
            flags: r.u32()?,
        };
        r.finish()?;
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        validate_block_count(self.block_count)?;
        validate_lba_range(self.lba, u64::from(self.block_count))?;
        validate_known_flags(self.flags, READ_FLAGS_ALLOWED, "read flags")
    }
}

/// BLOCK_READ_RESPONSE payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockReadResponse {
    pub lba: u64,
    pub block_count: u32,
    pub status: u32,
    pub data: Vec<u8>,
}

impl BlockReadResponse {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(28 + self.data.len());
        put_u64(&mut out, self.lba);
        put_u32(&mut out, self.block_count);
        put_u32(
            &mut out,
            u32::try_from(self.data.len()).map_err(|_| ProtocolError::LengthOverflow)?,
        );
        put_u32(&mut out, crc32c::crc32c(&self.data));
        put_u32(&mut out, self.status);
        put_u32(&mut out, 0);
        out.extend_from_slice(&self.data);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let lba = r.u64()?;
        let block_count = r.u32()?;
        let data_len = r.u32()? as usize;
        let data_crc = r.u32()?;
        let status = r.u32()?;
        r.zeroes(4)?;
        if data_len > MAX_BLOCK_DATA_LEN {
            return Err(invalid("data_len", "exceeds maximum block data length"));
        }
        let data = r.take(data_len)?.to_vec();
        r.finish()?;
        let value = Self {
            lba,
            block_count,
            status,
            data,
        };
        value.validate()?;
        let actual_crc = crc32c::crc32c(&value.data);
        if actual_crc != data_crc {
            return Err(ProtocolError::PayloadCrcMismatch {
                expected: data_crc,
                actual: actual_crc,
            });
        }
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        validate_block_count(self.block_count)?;
        validate_lba_range(self.lba, u64::from(self.block_count))?;
        if self.data.len() > MAX_BLOCK_DATA_LEN {
            return Err(invalid("data", "exceeds maximum block data length"));
        }
        if self.status == STATUS_OK {
            if self.data.is_empty() {
                return Err(invalid("data", "successful reads must carry data"));
            }
        } else if !self.data.is_empty() {
            return Err(invalid("data", "error responses must not carry data"));
        }
        Ok(())
    }
}

/// BLOCK_WRITE request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockWrite {
    pub lba: u64,
    pub block_count: u32,
    pub flags: u32,
    pub data: Vec<u8>,
}

impl BlockWrite {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(24 + self.data.len());
        put_u64(&mut out, self.lba);
        put_u32(&mut out, self.block_count);
        put_u32(
            &mut out,
            u32::try_from(self.data.len()).map_err(|_| ProtocolError::LengthOverflow)?,
        );
        put_u32(&mut out, crc32c::crc32c(&self.data));
        put_u32(&mut out, self.flags);
        out.extend_from_slice(&self.data);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let lba = r.u64()?;
        let block_count = r.u32()?;
        let data_len = r.u32()? as usize;
        let data_crc = r.u32()?;
        let flags = r.u32()?;
        if data_len > MAX_BLOCK_DATA_LEN {
            return Err(invalid("data_len", "exceeds maximum block data length"));
        }
        let data = r.take(data_len)?.to_vec();
        r.finish()?;
        let value = Self {
            lba,
            block_count,
            flags,
            data,
        };
        value.validate()?;
        let actual_crc = crc32c::crc32c(&value.data);
        if actual_crc != data_crc {
            return Err(ProtocolError::PayloadCrcMismatch {
                expected: data_crc,
                actual: actual_crc,
            });
        }
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        validate_block_count(self.block_count)?;
        validate_lba_range(self.lba, u64::from(self.block_count))?;
        validate_known_flags(self.flags, WRITE_FLAGS_ALLOWED, "write flags")?;
        if self.data.is_empty() {
            return Err(invalid("data", "write must carry data"));
        }
        if self.data.len() > MAX_BLOCK_DATA_LEN {
            return Err(invalid("data", "exceeds maximum block data length"));
        }
        Ok(())
    }
}

/// BLOCK_WRITE_RESPONSE payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockWriteResponse {
    pub lba: u64,
    pub block_count: u32,
    pub status: u32,
    pub journal_sequence: u64,
}

impl BlockWriteResponse {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(24);
        put_u64(&mut out, self.lba);
        put_u32(&mut out, self.block_count);
        put_u32(&mut out, self.status);
        put_u64(&mut out, self.journal_sequence);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            lba: r.u64()?,
            block_count: r.u32()?,
            status: r.u32()?,
            journal_sequence: r.u64()?,
        };
        r.finish()?;
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        validate_block_count(self.block_count)?;
        validate_lba_range(self.lba, u64::from(self.block_count))
    }
}

/// BLOCK_DEALLOCATE request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockDeallocate {
    pub lba: u64,
    pub block_count: u64,
}

impl BlockDeallocate {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(24);
        put_u64(&mut out, self.lba);
        put_u64(&mut out, self.block_count);
        put_u32(&mut out, 0);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            lba: r.u64()?,
            block_count: r.u64()?,
        };
        r.zeroes(8)?;
        r.finish()?;
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.block_count == 0 {
            return Err(invalid("block_count", "must be nonzero"));
        }
        validate_lba_range(self.lba, self.block_count)
    }
}

/// BLOCK_DEALLOCATE_RESPONSE payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockDeallocateResponse {
    pub lba: u64,
    pub block_count: u64,
    pub status: u32,
}

impl BlockDeallocateResponse {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(24);
        put_u64(&mut out, self.lba);
        put_u64(&mut out, self.block_count);
        put_u32(&mut out, self.status);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            lba: r.u64()?,
            block_count: r.u64()?,
            status: r.u32()?,
        };
        r.zeroes(4)?;
        r.finish()?;
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.block_count == 0 {
            return Err(invalid("block_count", "must be nonzero"));
        }
        validate_lba_range(self.lba, self.block_count)
    }
}

/// FLUSH request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flush {
    pub transaction_id: u64,
}

impl Flush {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(16);
        put_u64(&mut out, self.transaction_id);
        put_u32(&mut out, 0);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let transaction_id = r.u64()?;
        r.zeroes(8)?;
        r.finish()?;
        Ok(Self { transaction_id })
    }
}

/// FLUSH_RESPONSE payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlushResponse {
    pub transaction_id: u64,
    pub status: u32,
    pub committed_sequence: u64,
}

impl FlushResponse {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(24);
        put_u64(&mut out, self.transaction_id);
        put_u32(&mut out, self.status);
        put_u32(&mut out, 0);
        put_u64(&mut out, self.committed_sequence);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let transaction_id = r.u64()?;
        let status = r.u32()?;
        r.zeroes(4)?;
        let committed_sequence = r.u64()?;
        r.finish()?;
        Ok(Self {
            transaction_id,
            status,
            committed_sequence,
        })
    }
}

/// HEARTBEAT request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heartbeat {
    pub monotonic_ms: u64,
    pub queue_depth: u32,
}

impl Heartbeat {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(16);
        put_u64(&mut out, self.monotonic_ms);
        put_u32(&mut out, self.queue_depth);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let monotonic_ms = r.u64()?;
        let queue_depth = r.u32()?;
        r.zeroes(4)?;
        r.finish()?;
        Ok(Self {
            monotonic_ms,
            queue_depth,
        })
    }
}

/// HEARTBEAT_ACK payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeartbeatAck {
    pub echoed_ms: u64,
    pub server_queue_depth: u32,
    pub health_flags: u32,
    pub server_monotonic_ms: u64,
}

impl HeartbeatAck {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        validate_known_flags(self.health_flags, HEALTH_FLAGS_ALLOWED, "health flags")?;
        let mut out = Vec::with_capacity(24);
        put_u64(&mut out, self.echoed_ms);
        put_u32(&mut out, self.server_queue_depth);
        put_u32(&mut out, self.health_flags);
        put_u64(&mut out, self.server_monotonic_ms);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            echoed_ms: r.u64()?,
            server_queue_depth: r.u32()?,
            health_flags: r.u32()?,
            server_monotonic_ms: r.u64()?,
        };
        r.finish()?;
        validate_known_flags(value.health_flags, HEALTH_FLAGS_ALLOWED, "health flags")?;
        Ok(value)
    }
}

/// ERROR payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorPayload {
    pub code: u32,
    pub severity: u16,
    pub retry_after_ms: u32,
    pub detail: u32,
    pub message: String,
}

impl ErrorPayload {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(20 + self.message.len());
        put_u32(&mut out, self.code);
        put_u16(&mut out, self.severity);
        put_u16(&mut out, 0);
        put_u32(&mut out, self.retry_after_ms);
        put_u32(&mut out, self.detail);
        put_u16(
            &mut out,
            u16::try_from(self.message.len()).map_err(|_| ProtocolError::LengthOverflow)?,
        );
        put_u16(&mut out, 0);
        out.extend_from_slice(self.message.as_bytes());
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let code = r.u32()?;
        let severity = r.u16()?;
        r.zeroes(2)?;
        let retry_after_ms = r.u32()?;
        let detail = r.u32()?;
        let message_len = r.u16()? as usize;
        r.zeroes(2)?;
        if message_len > MAX_ERROR_MESSAGE_LEN {
            return Err(invalid(
                "message_len",
                "exceeds maximum error message length",
            ));
        }
        let message_bytes = r.take(message_len)?;
        let message = std::str::from_utf8(message_bytes)
            .map_err(|_| ProtocolError::InvalidUtf8 { field: "message" })?
            .to_owned();
        r.finish()?;
        let value = Self {
            code,
            severity,
            retry_after_ms,
            detail,
            message,
        };
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if !matches!(
            self.severity,
            severity::INFO | severity::RECOVERABLE | severity::TRANSIENT | severity::FATAL
        ) {
            return Err(invalid("severity", "must be 1..=4"));
        }
        if self.message.len() > MAX_ERROR_MESSAGE_LEN {
            return Err(invalid("message", "exceeds maximum error message length"));
        }
        Ok(())
    }
}

/// CANCEL request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cancel {
    pub target_request_id: u64,
    pub reason: u32,
}

impl Cancel {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        if self.target_request_id == 0 {
            return Err(invalid("target_request_id", "must be nonzero"));
        }
        let mut out = Vec::with_capacity(16);
        put_u64(&mut out, self.target_request_id);
        put_u32(&mut out, self.reason);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let target_request_id = r.u64()?;
        let reason = r.u32()?;
        r.zeroes(4)?;
        r.finish()?;
        if target_request_id == 0 {
            return Err(invalid("target_request_id", "must be nonzero"));
        }
        Ok(Self {
            target_request_id,
            reason,
        })
    }
}

/// CANCEL_ACK payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelAck {
    pub target_request_id: u64,
    pub status: u32,
}

impl CancelAck {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(16);
        put_u64(&mut out, self.target_request_id);
        put_u32(&mut out, self.status);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            target_request_id: r.u64()?,
            status: r.u32()?,
        };
        r.zeroes(4)?;
        r.finish()?;
        Ok(value)
    }
}

/// SESSION_CLOSE request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionClose {
    pub reason: u32,
}

impl SessionClose {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(8);
        put_u32(&mut out, self.reason);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let reason = r.u32()?;
        r.zeroes(4)?;
        r.finish()?;
        Ok(Self { reason })
    }
}

/// SESSION_CLOSE_ACK payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionCloseAck {
    pub status: u32,
}

impl SessionCloseAck {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(8);
        put_u32(&mut out, self.status);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let status = r.u32()?;
        r.zeroes(4)?;
        r.finish()?;
        Ok(Self { status })
    }
}

/// SESSION_RESET request payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionReset {
    pub last_committed_sequence: u64,
}

impl SessionReset {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(16);
        put_u64(&mut out, self.last_committed_sequence);
        put_u32(&mut out, 0);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let last_committed_sequence = r.u64()?;
        r.zeroes(8)?;
        r.finish()?;
        Ok(Self {
            last_committed_sequence,
        })
    }
}

/// SESSION_RESET_ACK payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionResetAck {
    pub status: u32,
    pub last_committed_sequence: u64,
}

impl SessionResetAck {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(16);
        put_u32(&mut out, self.status);
        put_u32(&mut out, 0);
        put_u64(&mut out, self.last_committed_sequence);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let status = r.u32()?;
        r.zeroes(4)?;
        let last_committed_sequence = r.u64()?;
        r.finish()?;
        Ok(Self {
            status,
            last_committed_sequence,
        })
    }
}

/// RECOVERY_STATUS payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryStatus {
    pub state: u32,
    pub journal_entries: u32,
    pub last_committed_sequence: u64,
    pub replay_start_lba: u64,
    pub replay_block_count: u64,
}

impl RecoveryStatus {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(32);
        put_u32(&mut out, self.state);
        put_u32(&mut out, self.journal_entries);
        put_u64(&mut out, self.last_committed_sequence);
        put_u64(&mut out, self.replay_start_lba);
        put_u64(&mut out, self.replay_block_count);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            state: r.u32()?,
            journal_entries: r.u32()?,
            last_committed_sequence: r.u64()?,
            replay_start_lba: r.u64()?,
            replay_block_count: r.u64()?,
        };
        r.finish()?;
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.state > RECOVERY_STATE_COMPLETE {
            return Err(invalid("state", "must be in 0..=3"));
        }
        Ok(())
    }
}

/// RECOVERY_COMPLETE payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryComplete {
    pub status: u32,
    pub recovered_transactions: u32,
    pub last_committed_sequence: u64,
}

impl RecoveryComplete {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(16);
        put_u32(&mut out, self.status);
        put_u32(&mut out, self.recovered_transactions);
        put_u64(&mut out, self.last_committed_sequence);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let value = Self {
            status: r.u32()?,
            recovered_transactions: r.u32()?,
            last_committed_sequence: r.u64()?,
        };
        r.finish()?;
        Ok(value)
    }
}

/// DISCONNECT payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disconnect {
    pub reason: u32,
}

impl Disconnect {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut out = Vec::with_capacity(8);
        put_u32(&mut out, self.reason);
        put_u32(&mut out, 0);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader::new(bytes);
        let reason = r.u32()?;
        r.zeroes(4)?;
        r.finish()?;
        Ok(Self { reason })
    }
}

fn validate_max_payload(value: u32, field: &'static str) -> Result<(), ProtocolError> {
    if !(MIN_NEGOTIATED_PAYLOAD..=MAX_PAYLOAD_LEN).contains(&value) {
        return Err(invalid(
            field,
            "must be within MIN_NEGOTIATED_PAYLOAD..=MAX_PAYLOAD_LEN",
        ));
    }
    Ok(())
}

fn validate_block_size(value: u32) -> Result<(), ProtocolError> {
    if !(MIN_BLOCK_SIZE..=MAX_BLOCK_SIZE).contains(&value) || !value.is_power_of_two() {
        return Err(invalid(
            "block_size",
            "must be a power of two in MIN_BLOCK_SIZE..=MAX_BLOCK_SIZE",
        ));
    }
    Ok(())
}

fn validate_block_count(value: u32) -> Result<(), ProtocolError> {
    if value == 0 || value > MAX_REQUEST_BLOCKS {
        return Err(invalid("block_count", "must be in 1..=MAX_REQUEST_BLOCKS"));
    }
    Ok(())
}

fn validate_lba_range(lba: u64, block_count: u64) -> Result<(), ProtocolError> {
    if block_count == 0 {
        return Err(invalid("block_count", "must be nonzero"));
    }
    lba.checked_add(block_count)
        .ok_or_else(|| invalid("lba", "LBA range overflows u64"))?;
    Ok(())
}

fn validate_known_flags(
    value: u32,
    allowed: u32,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if value & !allowed != 0 {
        return Err(invalid(field, "contains unknown bits"));
    }
    Ok(())
}

fn validate_auth_method(method: u8) -> Result<(), ProtocolError> {
    if !matches!(
        method,
        AUTH_METHOD_PAIRING_HMAC_SHA256 | AUTH_METHOD_TLS_EXPORTER
    ) {
        return Err(invalid("method", "unknown authentication method"));
    }
    Ok(())
}

fn validate_device_string(field: &'static str, value: &str) -> Result<(), ProtocolError> {
    if value.len() > MAX_DEVICE_STRING_LEN {
        return Err(invalid(field, "exceeds MAX_DEVICE_STRING_LEN UTF-8 bytes"));
    }
    Ok(())
}

fn put_name(out: &mut Vec<u8>, field: &'static str, value: &str) -> Result<(), ProtocolError> {
    if value.len() > MAX_NAME_LEN {
        return Err(invalid(field, "exceeds MAX_NAME_LEN UTF-8 bytes"));
    }
    put_u16(
        out,
        u16::try_from(value.len()).map_err(|_| ProtocolError::LengthOverflow)?,
    );
    out.extend_from_slice(value.as_bytes());
    Ok(())
}

fn put_device_string(
    out: &mut Vec<u8>,
    field: &'static str,
    value: &str,
) -> Result<(), ProtocolError> {
    validate_device_string(field, value)?;
    put_u16(
        out,
        u16::try_from(value.len()).map_err(|_| ProtocolError::LengthOverflow)?,
    );
    out.extend_from_slice(value.as_bytes());
    Ok(())
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], ProtocolError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or(ProtocolError::LengthOverflow)?;
        if end > self.bytes.len() {
            return Err(ProtocolError::BufferTooShort {
                needed: end,
                actual: self.bytes.len(),
            });
        }
        let slice = &self.bytes[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ProtocolError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, ProtocolError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64, ProtocolError> {
        let bytes = self.take(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn array16(&mut self) -> Result<[u8; 16], ProtocolError> {
        let bytes = self.take(16)?;
        let mut out = [0u8; 16];
        out.copy_from_slice(bytes);
        Ok(out)
    }

    fn array32(&mut self) -> Result<[u8; 32], ProtocolError> {
        let bytes = self.take(32)?;
        let mut out = [0u8; 32];
        out.copy_from_slice(bytes);
        Ok(out)
    }

    fn zeroes(&mut self, count: usize) -> Result<(), ProtocolError> {
        if self.take(count)?.iter().any(|&b| b != 0) {
            return Err(ProtocolError::NonZeroReserved);
        }
        Ok(())
    }

    fn name(&mut self, field: &'static str) -> Result<String, ProtocolError> {
        let len = self.u16()? as usize;
        if len > MAX_NAME_LEN {
            return Err(invalid(field, "exceeds MAX_NAME_LEN UTF-8 bytes"));
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| ProtocolError::InvalidUtf8 { field })
    }

    fn device_string(&mut self, field: &'static str) -> Result<String, ProtocolError> {
        let len = self.u16()? as usize;
        if len > MAX_DEVICE_STRING_LEN {
            return Err(invalid(field, "exceeds MAX_DEVICE_STRING_LEN UTF-8 bytes"));
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| ProtocolError::InvalidUtf8 { field })
    }

    fn finish(&self) -> Result<(), ProtocolError> {
        if self.remaining() == 0 {
            Ok(())
        } else {
            Err(ProtocolError::TrailingBytes(self.remaining()))
        }
    }
}
