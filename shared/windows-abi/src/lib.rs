//! Versioned control ABI shared by the HyperDrive Storport virtual miniport
//! and the Windows service.
//!
//! Version 1 uses the Storport service-IRP model: HyperDriveVmd does not own a
//! control device. User mode finds the root-enumerated adapter device by
//! [`HDX_HARDWARE_ID`], opens its `\\?\GLOBALROOT\Device\...` path, and sends
//! `IOCTL_MINIPORT_PROCESS_SERVICE_IRP` ([`HDX_SERVICE_IOCTL`]) with a 16-byte
//! [`HdxIoctlEnvelope`] followed by a command payload (`METHOD_BUFFERED`).
//! Commands are [`HDX_CMD_GET_VERSION`], [`HDX_CMD_GET_PENDING_REQUEST`],
//! [`HDX_CMD_COMPLETE_REQUEST`], [`HDX_CMD_QUERY_DEVICE_STATE`], and
//! [`HDX_CMD_CONFIGURE_DEVICE`]. Every response echoes the command in a
//! response envelope followed by the response payload.
//!
//! The driver holds a bounded FIFO queue of up to [`HDX_DRIVER_QUEUE_DEPTH`]
//! SCSI requests and exposes them through `HDX_CMD_GET_PENDING_REQUEST`; the
//! service completes each delivered request with `HDX_CMD_COMPLETE_REQUEST`.
//! The wire layout is mirrored in
//! `driver/interfaces/hyperdrive_ioctl.h`; every structure is fixed-width and
//! layout is checked by compile-time assertions and tests.
//!
//! Nothing in this crate performs I/O. It is pure, safe Rust shared by the
//! driver-side protocol tests, the service's driver bridge, and diagnostic
//! tools.

#![forbid(unsafe_code)]

use std::fmt;

/// ABI version implemented by this crate.
pub const HDX_ABI_VERSION: u32 = 1;
/// Driver major version reported through `HDX_CMD_GET_VERSION`.
pub const HDX_DRIVER_VERSION_MAJOR: u16 = 0;
/// Driver minor version reported through `HDX_CMD_GET_VERSION`.
pub const HDX_DRIVER_VERSION_MINOR: u16 = 3;
/// Driver patch version reported through `HDX_CMD_GET_VERSION`.
pub const HDX_DRIVER_VERSION_PATCH: u16 = 0;

/// `FILE_DEVICE_CONTROLLER` used by `IOCTL_MINIPORT_PROCESS_SERVICE_IRP`.
pub const HDX_FILE_DEVICE_CONTROLLER: u32 = 4;
/// Function code of `IOCTL_MINIPORT_PROCESS_SERVICE_IRP` (`0x040E`).
pub const HDX_IOCTL_SERVICE_FUNCTION: u32 = 0x040E;
/// `FILE_READ_DATA | FILE_WRITE_DATA` (`FILE_READ_ACCESS | FILE_WRITE_ACCESS`).
pub const HDX_FILE_READ_WRITE_ACCESS: u32 = 3;
/// `IOCTL_MINIPORT_PROCESS_SERVICE_IRP`, the only IOCTL sent to the root
/// adapter device. Storport forwards it to `HwProcessServiceRequest`.
pub const HDX_SERVICE_IOCTL: u32 = ctl_code(
    HDX_FILE_DEVICE_CONTROLLER,
    HDX_IOCTL_SERVICE_FUNCTION,
    HDX_METHOD_BUFFERED,
    HDX_FILE_READ_WRITE_ACCESS,
);
/// Root-enumerated hardware ID of the virtual miniport (matched
/// case-insensitively in the device's `SPDRP_HARDWAREID` list).
pub const HDX_HARDWARE_ID: &str = "ROOT\\HYPERDRIVEVMD";
/// Prefix prepended to `SPDRP_PHYSICAL_DEVICE_OBJECT_NAME` before `CreateFileW`.
pub const HDX_GLOBALROOT_PREFIX: &str = "\\\\?\\GLOBALROOT";

/// `METHOD_BUFFERED`.
pub const HDX_METHOD_BUFFERED: u32 = 0;

/// Computes a Windows `CTL_CODE` value.
#[must_use]
pub const fn ctl_code(device_type: u32, function: u32, method: u32, access: u32) -> u32 {
    (device_type << 16) | (access << 14) | (function << 2) | method
}

/// Command: returns [`HdxVersionInfo`] (40-byte payload; empty request payload).
pub const HDX_CMD_GET_VERSION: u32 = 1;
/// Command: returns the pending request packet, or zero bytes of output when
/// the queue is empty (empty request payload).
pub const HDX_CMD_GET_PENDING_REQUEST: u32 = 2;
/// Command: completes the pending request. Request payload is
/// [`HdxCompletionHeader`] plus READ payload; response payload is empty.
pub const HDX_CMD_COMPLETE_REQUEST: u32 = 3;
/// Command: returns [`HdxDeviceState`] (64-byte payload; empty request
/// payload).
pub const HDX_CMD_QUERY_DEVICE_STATE: u32 = 4;
/// Command: replaces the device geometry/identity. Request payload is
/// [`HdxDeviceConfig`] (112 bytes); response payload is empty.
pub const HDX_CMD_CONFIGURE_DEVICE: u32 = 5;

/// Maximum logical block size accepted by ABI v1 (4 KiB only in v1 drivers).
pub const HDX_SUPPORTED_BLOCK_SIZE: u32 = 4096;
/// Maximum blocks covered by one queued request in ABI v1.
pub const HDX_MAX_REQUEST_BLOCKS: u32 = 256;
/// Maximum number of SCSI requests the driver tracks concurrently in its
/// bounded FIFO queue.
pub const HDX_DRIVER_QUEUE_DEPTH: u32 = 64;
/// Maximum data payload in one request or completion packet (1 MiB).
pub const HDX_MAX_REQUEST_DATA_BYTES: usize =
    HDX_MAX_REQUEST_BLOCKS as usize * HDX_SUPPORTED_BLOCK_SIZE as usize;
/// Fixed header size of requests and completions.
pub const HDX_PACKET_HEADER_SIZE: usize = 64;
/// Maximum buffered packet size (header plus data payload).
pub const HDX_MAX_PACKET_SIZE: usize = HDX_PACKET_HEADER_SIZE + HDX_MAX_REQUEST_DATA_BYTES;
/// Fixed size of the IOCTL request and response envelope.
pub const HDX_IOCTL_ENVELOPE_SIZE: usize = 16;
/// Output buffer size a service should pass to `HDX_CMD_GET_PENDING_REQUEST`
/// (envelope plus the largest possible request packet).
pub const HDX_GET_REQUEST_BUFFER_SIZE: usize = HDX_IOCTL_ENVELOPE_SIZE + HDX_MAX_PACKET_SIZE;

/// Request opcodes.
pub const HDX_OP_READ: u32 = 1;
/// Write blocks; payload follows the request header.
pub const HDX_OP_WRITE: u32 = 2;
/// Flush all prior writes; `lba` and `block_count` are zero.
pub const HDX_OP_FLUSH: u32 = 3;
/// Deallocate (trim/unmap) blocks; `lba` and `block_count` identify the range.
pub const HDX_OP_UNMAP: u32 = 4;

/// Request flag: force unit access (write must be durable before completion).
pub const HDX_REQ_FLAG_FUA: u32 = 1;

/// Version-information capabilities bitmask.
pub const HDX_CAP_FLUSH: u32 = 1 << 0;
/// Driver supports the UNMAP opcode.
pub const HDX_CAP_UNMAP: u32 = 1 << 1;
/// Driver supports `HDX_CMD_CONFIGURE_DEVICE`.
pub const HDX_CAP_CONFIGURE: u32 = 1 << 2;
/// Driver queues multiple concurrent SCSI requests (up to `max_inflight`)
/// and delivers them in FIFO order.
pub const HDX_CAP_MULTI_QUEUE: u32 = 1 << 3;
/// Capabilities implemented by ABI v1 drivers of this release.
pub const HDX_CAPABILITIES: u32 =
    HDX_CAP_FLUSH | HDX_CAP_UNMAP | HDX_CAP_CONFIGURE | HDX_CAP_MULTI_QUEUE;

/// Device configuration flag: read-only media.
pub const HDX_CONFIG_FLAG_READ_ONLY: u32 = 1 << 0;

/// Completion/request status: success.
pub const HDX_STATUS_SUCCESS: u32 = 0;
/// The request header, opcode, or flags were invalid.
pub const HDX_STATUS_INVALID_REQUEST: u32 = 1;
/// The backing storage operation failed.
pub const HDX_STATUS_IO_ERROR: u32 = 2;
/// The backing storage operation timed out.
pub const HDX_STATUS_TIMEOUT: u32 = 3;
/// No phone/backing store is connected.
pub const HDX_STATUS_NOT_CONNECTED: u32 = 4;
/// The LBA range is outside the configured capacity.
pub const HDX_STATUS_OUT_OF_RANGE: u32 = 5;
/// The operation is not supported (for example UNMAP when trim is disabled).
pub const HDX_STATUS_UNSUPPORTED: u32 = 6;
/// The request was cancelled or aborted before completion.
pub const HDX_STATUS_CANCELLED: u32 = 7;
/// The device or queue is busy; retry later.
pub const HDX_STATUS_BUSY: u32 = 8;
/// Internal or protocol error.
pub const HDX_STATUS_INTERNAL: u32 = 9;
/// Caller-provided buffer is too small for the packet.
pub const HDX_STATUS_BUFFER_TOO_SMALL: u32 = 10;

/// Drive letter-independent vendor identity reported through SCSI INQUIRY.
pub const HDX_VENDOR_ID: &[u8; 8] = b"HyperDrv";
/// Default product identity.
pub const HDX_PRODUCT_ID: &[u8; 16] = b"X Virtual Disk  ";

/// Errors decoding or validating ABI packets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AbiError {
    /// Buffer is shorter than the fixed header.
    Truncated,
    /// ABI version is not [`HDX_ABI_VERSION`].
    UnsupportedVersion(u32),
    /// Fixed header size field is not [`HDX_PACKET_HEADER_SIZE`].
    InvalidHeaderSize(u32),
    /// `total_size` does not equal header size plus payload length.
    InvalidTotalSize { total_size: u32, payload_len: u32 },
    /// Buffer length does not equal `total_size`.
    LengthMismatch { expected: usize, actual: usize },
    /// Opcode is unknown or was used with a non-zero payload.
    InvalidOpcode { opcode: u32, payload_len: u32 },
    /// Reserved fields must be zero.
    NonZeroReserved,
    /// Request ID is zero (request IDs are generated starting at 1).
    ZeroRequestId,
    /// Block size or block count is invalid for the opcode.
    InvalidGeometry(&'static str),
    /// Payload length does not match block count and block size.
    InvalidPayloadLength(&'static str),
    /// Status code is not recognized.
    UnknownStatus(u32),
    /// Reserved capability/config bits are set.
    InvalidFlags(&'static str),
    /// The 16-byte IOCTL envelope is malformed or inconsistent with the
    /// buffer length.
    InvalidEnvelope(&'static str),
    /// Envelope command is unknown or does not match the expected command.
    InvalidCommand(u32),
}

impl fmt::Display for AbiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => formatter.write_str("ABI buffer is shorter than the fixed header"),
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported ABI version {version}")
            }
            Self::InvalidHeaderSize(size) => write!(formatter, "invalid ABI header size {size}"),
            Self::InvalidTotalSize {
                total_size,
                payload_len,
            } => write!(
                formatter,
                "invalid packet total size {total_size} for payload length {payload_len}"
            ),
            Self::LengthMismatch { expected, actual } => write!(
                formatter,
                "packet length mismatch: header declares {expected} bytes, buffer has {actual}"
            ),
            Self::InvalidOpcode {
                opcode,
                payload_len,
            } => write!(
                formatter,
                "invalid request opcode {opcode} (payload length {payload_len})"
            ),
            Self::NonZeroReserved => formatter.write_str("reserved ABI fields must be zero"),
            Self::ZeroRequestId => formatter.write_str("request id must be nonzero"),
            Self::InvalidGeometry(reason) => write!(formatter, "invalid geometry: {reason}"),
            Self::InvalidPayloadLength(reason) => {
                write!(formatter, "invalid payload length: {reason}")
            }
            Self::UnknownStatus(status) => write!(formatter, "unknown completion status {status}"),
            Self::InvalidFlags(reason) => write!(formatter, "invalid flags: {reason}"),
            Self::InvalidEnvelope(reason) => write!(formatter, "invalid IOCTL envelope: {reason}"),
            Self::InvalidCommand(command) => write!(formatter, "invalid IOCTL command {command}"),
        }
    }
}

impl std::error::Error for AbiError {}

/// Returns true for defined completion status codes.
#[must_use]
pub const fn is_valid_status(status: u32) -> bool {
    status <= HDX_STATUS_BUFFER_TOO_SMALL
}

/// Returns true for defined IOCTL envelope commands.
#[must_use]
pub const fn is_valid_command(command: u32) -> bool {
    command >= HDX_CMD_GET_VERSION && command <= HDX_CMD_CONFIGURE_DEVICE
}

/// 16-byte little-endian IOCTL envelope used with [`HDX_SERVICE_IOCTL`].
///
/// `size` is the total number of bytes in the buffer (envelope plus payload),
/// `payload_len` is `size - 16`, and `command` is one of the `HDX_CMD_*`
/// values. Responses echo the request command.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdxIoctlEnvelope {
    pub size: u32,
    pub abi_version: u32,
    pub command: u32,
    pub payload_len: u32,
}

impl HdxIoctlEnvelope {
    /// Creates an envelope for `command` carrying `payload_len` payload bytes.
    #[must_use]
    pub const fn new(command: u32, payload_len: u32) -> Self {
        Self {
            size: (HDX_IOCTL_ENVELOPE_SIZE as u32).saturating_add(payload_len),
            abi_version: HDX_ABI_VERSION,
            command,
            payload_len,
        }
    }

    /// Encodes this envelope in little-endian wire order.
    #[must_use]
    pub fn encode(&self) -> [u8; HDX_IOCTL_ENVELOPE_SIZE] {
        let mut out = [0u8; HDX_IOCTL_ENVELOPE_SIZE];
        out[0..4].copy_from_slice(&self.size.to_le_bytes());
        out[4..8].copy_from_slice(&self.abi_version.to_le_bytes());
        out[8..12].copy_from_slice(&self.command.to_le_bytes());
        out[12..16].copy_from_slice(&self.payload_len.to_le_bytes());
        out
    }

    /// Decodes a 16-byte envelope without framing validation.
    pub fn decode(bytes: &[u8]) -> Result<Self, AbiError> {
        if bytes.len() < HDX_IOCTL_ENVELOPE_SIZE {
            return Err(AbiError::Truncated);
        }
        Ok(Self {
            size: read_u32(bytes, 0)?,
            abi_version: read_u32(bytes, 4)?,
            command: read_u32(bytes, 8)?,
            payload_len: read_u32(bytes, 12)?,
        })
    }

    /// Validates ABI version, total size, payload length, and command for a
    /// complete buffer of `total_len` bytes expected to carry
    /// `expected_command`.
    pub fn validate(&self, total_len: usize, expected_command: u32) -> Result<(), AbiError> {
        if self.abi_version != HDX_ABI_VERSION {
            return Err(AbiError::UnsupportedVersion(self.abi_version));
        }
        if total_len < HDX_IOCTL_ENVELOPE_SIZE {
            return Err(AbiError::InvalidEnvelope(
                "buffer shorter than 16-byte envelope",
            ));
        }
        if self.size as usize != total_len {
            return Err(AbiError::InvalidEnvelope(
                "envelope size does not match buffer length",
            ));
        }
        if self.payload_len as usize != total_len - HDX_IOCTL_ENVELOPE_SIZE {
            return Err(AbiError::InvalidEnvelope(
                "payload length does not match envelope size",
            ));
        }
        if !is_valid_command(self.command) || self.command != expected_command {
            return Err(AbiError::InvalidCommand(self.command));
        }
        Ok(())
    }

    /// Validates that `payload_len` is legal for this command's request.
    pub fn validate_command_payload(&self) -> Result<(), AbiError> {
        match self.command {
            HDX_CMD_GET_VERSION | HDX_CMD_GET_PENDING_REQUEST | HDX_CMD_QUERY_DEVICE_STATE => {
                if self.payload_len != 0 {
                    return Err(AbiError::InvalidPayloadLength(
                        "command takes no request payload",
                    ));
                }
            }
            HDX_CMD_COMPLETE_REQUEST => {
                let payload_len = self.payload_len as usize;
                if !(HDX_PACKET_HEADER_SIZE..=HDX_MAX_PACKET_SIZE).contains(&payload_len) {
                    return Err(AbiError::InvalidPayloadLength(
                        "completion request payload must be 64 bytes to 1 MiB + 64 bytes",
                    ));
                }
            }
            HDX_CMD_CONFIGURE_DEVICE => {
                if self.payload_len != 112 {
                    return Err(AbiError::InvalidPayloadLength(
                        "configure request payload must be 112 bytes",
                    ));
                }
            }
            other => return Err(AbiError::InvalidCommand(other)),
        }
        Ok(())
    }

    /// Validates that `payload_len` is legal for this command's response.
    pub fn validate_response_payload(&self) -> Result<(), AbiError> {
        let payload_len = self.payload_len as usize;
        let valid = match self.command {
            HDX_CMD_GET_VERSION => payload_len == 40,
            HDX_CMD_GET_PENDING_REQUEST => {
                payload_len == 0
                    || (HDX_PACKET_HEADER_SIZE..=HDX_MAX_PACKET_SIZE).contains(&payload_len)
            }
            HDX_CMD_COMPLETE_REQUEST | HDX_CMD_CONFIGURE_DEVICE => payload_len == 0,
            HDX_CMD_QUERY_DEVICE_STATE => payload_len == 64,
            other => return Err(AbiError::InvalidCommand(other)),
        };
        if !valid {
            return Err(AbiError::InvalidPayloadLength(
                "response payload length does not match command",
            ));
        }
        Ok(())
    }
}

fn encode_envelope(command: u32, payload: &[u8]) -> Vec<u8> {
    let payload_len = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let envelope = HdxIoctlEnvelope::new(command, payload_len);
    let mut bytes = Vec::with_capacity(HDX_IOCTL_ENVELOPE_SIZE + payload.len());
    bytes.extend_from_slice(&envelope.encode());
    bytes.extend_from_slice(payload);
    bytes
}

/// Encodes a complete IOCTL request buffer (envelope plus payload).
#[must_use]
pub fn encode_ioctl_request(command: u32, payload: &[u8]) -> Vec<u8> {
    encode_envelope(command, payload)
}

/// Encodes a complete IOCTL response buffer (envelope plus payload).
#[must_use]
pub fn encode_ioctl_response(command: u32, payload: &[u8]) -> Vec<u8> {
    encode_envelope(command, payload)
}

/// Decodes and validates a complete IOCTL response buffer, returning the
/// response envelope and the trailing payload slice.
pub fn decode_ioctl_response(
    expected_command: u32,
    bytes: &[u8],
) -> Result<(HdxIoctlEnvelope, &[u8]), AbiError> {
    let envelope = HdxIoctlEnvelope::decode(bytes)?;
    envelope.validate(bytes.len(), expected_command)?;
    envelope.validate_response_payload()?;
    let payload = bytes
        .get(HDX_IOCTL_ENVELOPE_SIZE..)
        .ok_or(AbiError::Truncated)?;
    Ok((envelope, payload))
}

/// Driver version information returned by `HDX_CMD_GET_VERSION`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdxVersionInfo {
    pub abi_version: u32,
    pub driver_version_major: u16,
    pub driver_version_minor: u16,
    pub driver_version_patch: u16,
    pub max_request_blocks: u16,
    pub block_size: u32,
    pub max_inflight: u32,
    pub capabilities: u32,
    pub reserved: [u32; 4],
}

impl Default for HdxVersionInfo {
    fn default() -> Self {
        Self::v1()
    }
}

impl HdxVersionInfo {
    /// Returns the ABI v1 descriptor for the multi-queue driver (version
    /// 0.3.0, up to [`HDX_DRIVER_QUEUE_DEPTH`] requests in flight).
    #[must_use]
    pub const fn v1() -> Self {
        Self {
            abi_version: HDX_ABI_VERSION,
            driver_version_major: HDX_DRIVER_VERSION_MAJOR,
            driver_version_minor: HDX_DRIVER_VERSION_MINOR,
            driver_version_patch: HDX_DRIVER_VERSION_PATCH,
            max_request_blocks: HDX_MAX_REQUEST_BLOCKS as u16,
            block_size: HDX_SUPPORTED_BLOCK_SIZE,
            max_inflight: HDX_DRIVER_QUEUE_DEPTH,
            capabilities: HDX_CAPABILITIES,
            reserved: [0; 4],
        }
    }

    /// Encodes the structure in little-endian wire order.
    #[must_use]
    pub fn encode(&self) -> [u8; 40] {
        let mut out = [0u8; 40];
        out[0..4].copy_from_slice(&self.abi_version.to_le_bytes());
        out[4..6].copy_from_slice(&self.driver_version_major.to_le_bytes());
        out[6..8].copy_from_slice(&self.driver_version_minor.to_le_bytes());
        out[8..10].copy_from_slice(&self.driver_version_patch.to_le_bytes());
        out[10..12].copy_from_slice(&self.max_request_blocks.to_le_bytes());
        out[12..16].copy_from_slice(&self.block_size.to_le_bytes());
        out[16..20].copy_from_slice(&self.max_inflight.to_le_bytes());
        out[20..24].copy_from_slice(&self.capabilities.to_le_bytes());
        for (index, value) in self.reserved.iter().enumerate() {
            let offset = 24 + index * 4;
            out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        out
    }

    /// Decodes and validates a version-information buffer.
    pub fn decode(bytes: &[u8]) -> Result<Self, AbiError> {
        if bytes.len() < 40 {
            return Err(AbiError::Truncated);
        }
        let value = Self {
            abi_version: read_u32(bytes, 0)?,
            driver_version_major: read_u16(bytes, 4)?,
            driver_version_minor: read_u16(bytes, 6)?,
            driver_version_patch: read_u16(bytes, 8)?,
            max_request_blocks: read_u16(bytes, 10)?,
            block_size: read_u32(bytes, 12)?,
            max_inflight: read_u32(bytes, 16)?,
            capabilities: read_u32(bytes, 20)?,
            reserved: [
                read_u32(bytes, 24)?,
                read_u32(bytes, 28)?,
                read_u32(bytes, 32)?,
                read_u32(bytes, 36)?,
            ],
        };
        value.validate()?;
        Ok(value)
    }

    /// Validates version, geometry, and capability fields.
    pub fn validate(&self) -> Result<(), AbiError> {
        if self.abi_version != HDX_ABI_VERSION {
            return Err(AbiError::UnsupportedVersion(self.abi_version));
        }
        if self.reserved != [0; 4] {
            return Err(AbiError::NonZeroReserved);
        }
        if self.block_size != HDX_SUPPORTED_BLOCK_SIZE {
            return Err(AbiError::InvalidGeometry("version block size"));
        }
        if self.max_request_blocks == 0
            || u32::from(self.max_request_blocks) > HDX_MAX_REQUEST_BLOCKS
        {
            return Err(AbiError::InvalidGeometry("max request blocks"));
        }
        if self.max_inflight == 0 || self.capabilities & !HDX_CAPABILITIES != 0 {
            return Err(AbiError::InvalidFlags("version capabilities"));
        }
        Ok(())
    }
}

/// Request header returned as the payload of `HDX_CMD_GET_PENDING_REQUEST`.
///
/// For [`HDX_OP_WRITE`], `payload_len == block_count * block_size` bytes of
/// block data immediately follow this header. Other opcodes have no payload.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdxRequestHeader {
    pub abi_version: u32,
    pub header_size: u32,
    pub total_size: u32,
    pub request_id: u32,
    pub opcode: u32,
    pub flags: u32,
    pub lba: u64,
    pub block_count: u32,
    pub block_size: u32,
    pub payload_len: u32,
    pub reserved0: u32,
    pub reserved1: u64,
    pub reserved2: u64,
}

impl HdxRequestHeader {
    /// Encodes this header into its fixed 64-byte wire form.
    #[must_use]
    pub fn encode(&self) -> [u8; HDX_PACKET_HEADER_SIZE] {
        let mut out = [0u8; HDX_PACKET_HEADER_SIZE];
        out[0..4].copy_from_slice(&self.abi_version.to_le_bytes());
        out[4..8].copy_from_slice(&self.header_size.to_le_bytes());
        out[8..12].copy_from_slice(&self.total_size.to_le_bytes());
        out[12..16].copy_from_slice(&self.request_id.to_le_bytes());
        out[16..20].copy_from_slice(&self.opcode.to_le_bytes());
        out[20..24].copy_from_slice(&self.flags.to_le_bytes());
        out[24..32].copy_from_slice(&self.lba.to_le_bytes());
        out[32..36].copy_from_slice(&self.block_count.to_le_bytes());
        out[36..40].copy_from_slice(&self.block_size.to_le_bytes());
        out[40..44].copy_from_slice(&self.payload_len.to_le_bytes());
        out[44..48].copy_from_slice(&self.reserved0.to_le_bytes());
        out[48..56].copy_from_slice(&self.reserved1.to_le_bytes());
        out[56..64].copy_from_slice(&self.reserved2.to_le_bytes());
        out
    }

    /// Decodes a 64-byte request header without context validation.
    pub fn decode(bytes: &[u8]) -> Result<Self, AbiError> {
        if bytes.len() < HDX_PACKET_HEADER_SIZE {
            return Err(AbiError::Truncated);
        }
        Ok(Self {
            abi_version: read_u32(bytes, 0)?,
            header_size: read_u32(bytes, 4)?,
            total_size: read_u32(bytes, 8)?,
            request_id: read_u32(bytes, 12)?,
            opcode: read_u32(bytes, 16)?,
            flags: read_u32(bytes, 20)?,
            lba: read_u64(bytes, 24)?,
            block_count: read_u32(bytes, 32)?,
            block_size: read_u32(bytes, 36)?,
            payload_len: read_u32(bytes, 40)?,
            reserved0: read_u32(bytes, 44)?,
            reserved1: read_u64(bytes, 48)?,
            reserved2: read_u64(bytes, 56)?,
        })
    }

    /// Validates header framing, opcode, geometry, and payload length.
    pub fn validate(&self) -> Result<(), AbiError> {
        validate_common(
            self.abi_version,
            self.header_size,
            self.total_size,
            self.payload_len,
        )?;
        if self.request_id == 0 {
            return Err(AbiError::ZeroRequestId);
        }
        if self.reserved0 != 0 || self.reserved1 != 0 || self.reserved2 != 0 {
            return Err(AbiError::NonZeroReserved);
        }
        if self.flags & !HDX_REQ_FLAG_FUA != 0 {
            return Err(AbiError::InvalidFlags("request flags"));
        }
        match self.opcode {
            HDX_OP_READ => {
                if self.flags != 0 || self.lba.checked_add(u64::from(self.block_count)).is_none() {
                    return Err(AbiError::InvalidGeometry("read flags or range"));
                }
                validate_transfer(self.block_size, self.block_count, self.payload_len, false)?;
            }
            HDX_OP_WRITE => {
                if self.lba.checked_add(u64::from(self.block_count)).is_none() {
                    return Err(AbiError::InvalidGeometry("write range"));
                }
                validate_transfer(self.block_size, self.block_count, self.payload_len, true)?;
            }
            HDX_OP_FLUSH => {
                if self.flags != 0
                    || self.lba != 0
                    || self.block_count != 0
                    || self.block_size != 0
                    || self.payload_len != 0
                {
                    return Err(AbiError::InvalidGeometry("flush fields must be zero"));
                }
            }
            HDX_OP_UNMAP => {
                if self.flags != 0 || self.lba.checked_add(u64::from(self.block_count)).is_none() {
                    return Err(AbiError::InvalidGeometry("unmap flags or range"));
                }
                validate_transfer(self.block_size, self.block_count, self.payload_len, false)?;
                if self.block_size != HDX_SUPPORTED_BLOCK_SIZE {
                    return Err(AbiError::InvalidGeometry("unmap block size"));
                }
            }
            other => {
                return Err(AbiError::InvalidOpcode {
                    opcode: other,
                    payload_len: self.payload_len,
                })
            }
        }
        Ok(())
    }

    /// Encodes a complete request packet (header plus payload).
    #[must_use]
    pub fn encode_packet(&self, payload: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HDX_PACKET_HEADER_SIZE + payload.len());
        bytes.extend_from_slice(&self.encode());
        bytes.extend_from_slice(payload);
        bytes
    }

    /// Decodes and validates a complete request packet, returning the header
    /// and the trailing payload slice.
    pub fn decode_packet(bytes: &[u8]) -> Result<(Self, &[u8]), AbiError> {
        let header = Self::decode(bytes)?;
        validate_common(
            header.abi_version,
            header.header_size,
            header.total_size,
            header.payload_len,
        )?;
        let expected = HDX_PACKET_HEADER_SIZE
            .checked_add(header.payload_len as usize)
            .ok_or(AbiError::InvalidPayloadLength("packet size overflow"))?;
        if bytes.len() != expected || header.total_size as usize != expected {
            return Err(AbiError::LengthMismatch {
                expected,
                actual: bytes.len(),
            });
        }
        header.validate()?;
        let payload = bytes
            .get(HDX_PACKET_HEADER_SIZE..)
            .ok_or(AbiError::Truncated)?;
        Ok((header, payload))
    }
}

/// Completion header sent by the service as the payload of
/// `HDX_CMD_COMPLETE_REQUEST`.
///
/// For successful READ completions, `payload_len == block_count * block_size`
/// bytes of block data immediately follow this header. Other completions carry
/// no payload.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdxCompletionHeader {
    pub abi_version: u32,
    pub header_size: u32,
    pub total_size: u32,
    pub request_id: u32,
    pub status: u32,
    pub block_count: u32,
    pub payload_len: u32,
    pub reserved0: u32,
    pub lba: u64,
    pub committed_sequence: u64,
    pub reserved1: u64,
    pub reserved2: u64,
}

impl HdxCompletionHeader {
    /// Creates a completion header for `request_id` and `status`.
    #[must_use]
    pub fn new(request_id: u32, status: u32, lba: u64) -> Self {
        Self {
            abi_version: HDX_ABI_VERSION,
            header_size: HDX_PACKET_HEADER_SIZE as u32,
            total_size: HDX_PACKET_HEADER_SIZE as u32,
            request_id,
            status,
            block_count: 0,
            payload_len: 0,
            reserved0: 0,
            lba,
            committed_sequence: 0,
            reserved1: 0,
            reserved2: 0,
        }
    }

    /// Encodes this header into its fixed 64-byte wire form.
    #[must_use]
    pub fn encode(&self) -> [u8; HDX_PACKET_HEADER_SIZE] {
        let mut out = [0u8; HDX_PACKET_HEADER_SIZE];
        out[0..4].copy_from_slice(&self.abi_version.to_le_bytes());
        out[4..8].copy_from_slice(&self.header_size.to_le_bytes());
        out[8..12].copy_from_slice(&self.total_size.to_le_bytes());
        out[12..16].copy_from_slice(&self.request_id.to_le_bytes());
        out[16..20].copy_from_slice(&self.status.to_le_bytes());
        out[20..24].copy_from_slice(&self.block_count.to_le_bytes());
        out[24..28].copy_from_slice(&self.payload_len.to_le_bytes());
        out[28..32].copy_from_slice(&self.reserved0.to_le_bytes());
        out[32..40].copy_from_slice(&self.lba.to_le_bytes());
        out[40..48].copy_from_slice(&self.committed_sequence.to_le_bytes());
        out[48..56].copy_from_slice(&self.reserved1.to_le_bytes());
        out[56..64].copy_from_slice(&self.reserved2.to_le_bytes());
        out
    }

    /// Decodes a 64-byte completion header without context validation.
    pub fn decode(bytes: &[u8]) -> Result<Self, AbiError> {
        if bytes.len() < HDX_PACKET_HEADER_SIZE {
            return Err(AbiError::Truncated);
        }
        Ok(Self {
            abi_version: read_u32(bytes, 0)?,
            header_size: read_u32(bytes, 4)?,
            total_size: read_u32(bytes, 8)?,
            request_id: read_u32(bytes, 12)?,
            status: read_u32(bytes, 16)?,
            block_count: read_u32(bytes, 20)?,
            payload_len: read_u32(bytes, 24)?,
            reserved0: read_u32(bytes, 28)?,
            lba: read_u64(bytes, 32)?,
            committed_sequence: read_u64(bytes, 40)?,
            reserved1: read_u64(bytes, 48)?,
            reserved2: read_u64(bytes, 56)?,
        })
    }

    /// Validates framing and reserved fields.
    pub fn validate(&self) -> Result<(), AbiError> {
        validate_common(
            self.abi_version,
            self.header_size,
            self.total_size,
            self.payload_len,
        )?;
        if self.request_id == 0 {
            return Err(AbiError::ZeroRequestId);
        }
        if self.reserved0 != 0 || self.reserved1 != 0 || self.reserved2 != 0 {
            return Err(AbiError::NonZeroReserved);
        }
        if !is_valid_status(self.status) {
            return Err(AbiError::UnknownStatus(self.status));
        }
        if self.payload_len > HDX_MAX_REQUEST_DATA_BYTES as u32 {
            return Err(AbiError::InvalidPayloadLength(
                "completion payload too large",
            ));
        }
        if self.payload_len == 0 && self.block_count != 0 && self.status == HDX_STATUS_SUCCESS {
            // A successful READ/UNMAP with blocks must carry a consistent count;
            // callers validate against the original request.
        }
        Ok(())
    }

    /// Encodes a complete completion packet (header plus payload).
    #[must_use]
    pub fn encode_packet(&self, payload: &[u8]) -> Vec<u8> {
        let mut header = *self;
        header.total_size = (HDX_PACKET_HEADER_SIZE + payload.len()) as u32;
        header.payload_len = payload.len() as u32;
        let mut bytes = Vec::with_capacity(HDX_PACKET_HEADER_SIZE + payload.len());
        bytes.extend_from_slice(&header.encode());
        bytes.extend_from_slice(payload);
        bytes
    }

    /// Decodes and validates a complete completion packet.
    pub fn decode_packet(bytes: &[u8]) -> Result<(Self, &[u8]), AbiError> {
        let header = Self::decode(bytes)?;
        validate_common(
            header.abi_version,
            header.header_size,
            header.total_size,
            header.payload_len,
        )?;
        let expected = HDX_PACKET_HEADER_SIZE
            .checked_add(header.payload_len as usize)
            .ok_or(AbiError::InvalidPayloadLength("packet size overflow"))?;
        if bytes.len() != expected || header.total_size as usize != expected {
            return Err(AbiError::LengthMismatch {
                expected,
                actual: bytes.len(),
            });
        }
        header.validate()?;
        let payload = bytes
            .get(HDX_PACKET_HEADER_SIZE..)
            .ok_or(AbiError::Truncated)?;
        Ok((header, payload))
    }
}

/// Device configuration sent as the payload of `HDX_CMD_CONFIGURE_DEVICE`.
///
/// A configuration replaces the geometry and identity used for subsequent
/// requests; any request already in flight keeps the geometry captured when it
/// was queued. String fields are fixed-width ASCII/UTF-8 bytes padded with
/// spaces or NULs.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdxDeviceConfig {
    pub abi_version: u32,
    pub header_size: u32,
    pub block_size: u32,
    pub flags: u32,
    pub capacity_blocks: u64,
    pub vendor: [u8; 16],
    pub product: [u8; 32],
    pub serial: [u8; 32],
    pub reserved: [u32; 2],
}

impl Default for HdxDeviceConfig {
    fn default() -> Self {
        Self::defaults()
    }
}

impl HdxDeviceConfig {
    /// Default baseline configuration: 4 GiB, 4 KiB blocks, fixed disk.
    #[must_use]
    pub const fn defaults() -> Self {
        let mut vendor = [b' '; 16];
        vendor[0] = b'H';
        vendor[1] = b'y';
        vendor[2] = b'p';
        vendor[3] = b'e';
        vendor[4] = b'r';
        vendor[5] = b'D';
        vendor[6] = b'r';
        vendor[7] = b'v';
        let mut product = [b' '; 32];
        let product_src = b"X Virtual Disk";
        let mut index = 0;
        while index < product_src.len() {
            product[index] = product_src[index];
            index += 1;
        }
        let mut serial = [b' '; 32];
        let serial_src = b"HDX-VMD-00000001";
        let mut index = 0;
        while index < serial_src.len() {
            serial[index] = serial_src[index];
            index += 1;
        }
        Self {
            abi_version: HDX_ABI_VERSION,
            header_size: 112,
            block_size: HDX_SUPPORTED_BLOCK_SIZE,
            flags: 0,
            capacity_blocks: 1_048_576,
            vendor,
            product,
            serial,
            reserved: [0; 2],
        }
    }

    /// Creates a validated configuration for a 4 KiB-block fixed disk.
    pub fn new(
        capacity_blocks: u64,
        read_only: bool,
        vendor: &[u8],
        product: &[u8],
        serial: &[u8],
    ) -> Result<Self, AbiError> {
        if capacity_blocks == 0 || capacity_blocks > (1u64 << 40) {
            return Err(AbiError::InvalidGeometry("capacity blocks"));
        }
        if vendor.len() > 16 || product.len() > 32 || serial.len() > 32 {
            return Err(AbiError::InvalidGeometry("identity string too long"));
        }
        if serial.is_empty() {
            return Err(AbiError::InvalidGeometry("serial must not be empty"));
        }
        let mut config = Self::defaults();
        config.capacity_blocks = capacity_blocks;
        config.flags = if read_only {
            HDX_CONFIG_FLAG_READ_ONLY
        } else {
            0
        };
        config.vendor = [b' '; 16];
        config.vendor[..vendor.len()].copy_from_slice(vendor);
        config.product = [b' '; 32];
        config.product[..product.len()].copy_from_slice(product);
        config.serial = [b' '; 32];
        config.serial[..serial.len()].copy_from_slice(serial);
        Ok(config)
    }

    /// Validates configuration fields.
    pub fn validate(&self) -> Result<(), AbiError> {
        if self.abi_version != HDX_ABI_VERSION {
            return Err(AbiError::UnsupportedVersion(self.abi_version));
        }
        if self.header_size != 112 {
            return Err(AbiError::InvalidHeaderSize(self.header_size));
        }
        if self.block_size != HDX_SUPPORTED_BLOCK_SIZE {
            return Err(AbiError::InvalidGeometry("config block size"));
        }
        if self.flags & !HDX_CONFIG_FLAG_READ_ONLY != 0 {
            return Err(AbiError::InvalidFlags("config flags"));
        }
        if self.capacity_blocks == 0 || self.capacity_blocks > (1u64 << 40) {
            return Err(AbiError::InvalidGeometry("capacity blocks"));
        }
        if self.reserved != [0; 2] {
            return Err(AbiError::NonZeroReserved);
        }
        if self.serial.iter().all(|byte| *byte == 0 || *byte == b' ') {
            return Err(AbiError::InvalidGeometry("serial must not be empty"));
        }
        Ok(())
    }

    /// Encodes this structure in little-endian order.
    #[must_use]
    pub fn encode(&self) -> [u8; 112] {
        let mut out = [0u8; 112];
        out[0..4].copy_from_slice(&self.abi_version.to_le_bytes());
        out[4..8].copy_from_slice(&self.header_size.to_le_bytes());
        out[8..12].copy_from_slice(&self.block_size.to_le_bytes());
        out[12..16].copy_from_slice(&self.flags.to_le_bytes());
        out[16..24].copy_from_slice(&self.capacity_blocks.to_le_bytes());
        out[24..40].copy_from_slice(&self.vendor);
        out[40..72].copy_from_slice(&self.product);
        out[72..104].copy_from_slice(&self.serial);
        out[104..108].copy_from_slice(&self.reserved[0].to_le_bytes());
        out[108..112].copy_from_slice(&self.reserved[1].to_le_bytes());
        out
    }

    /// Decodes and validates a configuration buffer.
    pub fn decode(bytes: &[u8]) -> Result<Self, AbiError> {
        if bytes.len() < 112 {
            return Err(AbiError::Truncated);
        }
        let mut vendor = [0u8; 16];
        vendor.copy_from_slice(bytes.get(24..40).ok_or(AbiError::Truncated)?);
        let mut product = [0u8; 32];
        product.copy_from_slice(bytes.get(40..72).ok_or(AbiError::Truncated)?);
        let mut serial = [0u8; 32];
        serial.copy_from_slice(bytes.get(72..104).ok_or(AbiError::Truncated)?);
        let value = Self {
            abi_version: read_u32(bytes, 0)?,
            header_size: read_u32(bytes, 4)?,
            block_size: read_u32(bytes, 8)?,
            flags: read_u32(bytes, 12)?,
            capacity_blocks: read_u64(bytes, 16)?,
            vendor,
            product,
            serial,
            reserved: [read_u32(bytes, 104)?, read_u32(bytes, 108)?],
        };
        value.validate()?;
        Ok(value)
    }
}

/// Device state returned as the payload of `HDX_CMD_QUERY_DEVICE_STATE`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdxDeviceState {
    pub abi_version: u32,
    pub header_size: u32,
    pub block_size: u32,
    pub flags: u32,
    pub capacity_blocks: u64,
    pub queue_depth: u32,
    pub in_flight: u32,
    pub completed_requests: u64,
    pub failed_requests: u64,
    pub reserved0: u32,
    pub reserved1: u32,
    pub reserved2: u64,
}

impl HdxDeviceState {
    /// Encodes the state in little-endian wire order.
    #[must_use]
    pub fn encode(&self) -> [u8; 64] {
        let mut out = [0u8; 64];
        out[0..4].copy_from_slice(&self.abi_version.to_le_bytes());
        out[4..8].copy_from_slice(&self.header_size.to_le_bytes());
        out[8..12].copy_from_slice(&self.block_size.to_le_bytes());
        out[12..16].copy_from_slice(&self.flags.to_le_bytes());
        out[16..24].copy_from_slice(&self.capacity_blocks.to_le_bytes());
        out[24..28].copy_from_slice(&self.queue_depth.to_le_bytes());
        out[28..32].copy_from_slice(&self.in_flight.to_le_bytes());
        out[32..40].copy_from_slice(&self.completed_requests.to_le_bytes());
        out[40..48].copy_from_slice(&self.failed_requests.to_le_bytes());
        out[48..52].copy_from_slice(&self.reserved0.to_le_bytes());
        out[52..56].copy_from_slice(&self.reserved1.to_le_bytes());
        out[56..64].copy_from_slice(&self.reserved2.to_le_bytes());
        out
    }

    /// Decodes and validates a device state buffer.
    pub fn decode(bytes: &[u8]) -> Result<Self, AbiError> {
        if bytes.len() < 64 {
            return Err(AbiError::Truncated);
        }
        let value = Self {
            abi_version: read_u32(bytes, 0)?,
            header_size: read_u32(bytes, 4)?,
            block_size: read_u32(bytes, 8)?,
            flags: read_u32(bytes, 12)?,
            capacity_blocks: read_u64(bytes, 16)?,
            queue_depth: read_u32(bytes, 24)?,
            in_flight: read_u32(bytes, 28)?,
            completed_requests: read_u64(bytes, 32)?,
            failed_requests: read_u64(bytes, 40)?,
            reserved0: read_u32(bytes, 48)?,
            reserved1: read_u32(bytes, 52)?,
            reserved2: read_u64(bytes, 56)?,
        };
        value.validate()?;
        Ok(value)
    }

    /// Validates state fields.
    pub fn validate(&self) -> Result<(), AbiError> {
        if self.abi_version != HDX_ABI_VERSION {
            return Err(AbiError::UnsupportedVersion(self.abi_version));
        }
        if self.header_size != 64 {
            return Err(AbiError::InvalidHeaderSize(self.header_size));
        }
        if self.block_size != HDX_SUPPORTED_BLOCK_SIZE {
            return Err(AbiError::InvalidGeometry("state block size"));
        }
        if self.flags & !HDX_CONFIG_FLAG_READ_ONLY != 0 {
            return Err(AbiError::InvalidFlags("state flags"));
        }
        if self.reserved0 != 0 || self.reserved1 != 0 || self.reserved2 != 0 {
            return Err(AbiError::NonZeroReserved);
        }
        Ok(())
    }
}

fn validate_common(
    abi_version: u32,
    header_size: u32,
    total_size: u32,
    payload_len: u32,
) -> Result<(), AbiError> {
    if abi_version != HDX_ABI_VERSION {
        return Err(AbiError::UnsupportedVersion(abi_version));
    }
    if header_size as usize != HDX_PACKET_HEADER_SIZE {
        return Err(AbiError::InvalidHeaderSize(header_size));
    }
    let expected = (HDX_PACKET_HEADER_SIZE as u32)
        .checked_add(payload_len)
        .ok_or(AbiError::InvalidPayloadLength("size overflow"))?;
    if total_size != expected {
        return Err(AbiError::InvalidTotalSize {
            total_size,
            payload_len,
        });
    }
    Ok(())
}

fn validate_transfer(
    block_size: u32,
    block_count: u32,
    payload_len: u32,
    expect_payload: bool,
) -> Result<(), AbiError> {
    if block_size != HDX_SUPPORTED_BLOCK_SIZE {
        return Err(AbiError::InvalidGeometry("transfer block size"));
    }
    if block_count == 0 || block_count > HDX_MAX_REQUEST_BLOCKS {
        return Err(AbiError::InvalidGeometry("transfer block count"));
    }
    let expected = block_count
        .checked_mul(block_size)
        .ok_or(AbiError::InvalidGeometry("transfer length overflow"))?;
    if expect_payload && payload_len != expected {
        return Err(AbiError::InvalidPayloadLength(
            "write payload must equal block_count * block_size",
        ));
    }
    if !expect_payload && payload_len != 0 {
        return Err(AbiError::InvalidPayloadLength(
            "read/unmap requests must not carry payload",
        ));
    }
    Ok(())
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, AbiError> {
    let slice = bytes.get(offset..offset + 2).ok_or(AbiError::Truncated)?;
    Ok(u16::from_le_bytes(
        slice.try_into().map_err(|_| AbiError::Truncated)?,
    ))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, AbiError> {
    let slice = bytes.get(offset..offset + 4).ok_or(AbiError::Truncated)?;
    Ok(u32::from_le_bytes(
        slice.try_into().map_err(|_| AbiError::Truncated)?,
    ))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, AbiError> {
    let slice = bytes.get(offset..offset + 8).ok_or(AbiError::Truncated)?;
    Ok(u64::from_le_bytes(
        slice.try_into().map_err(|_| AbiError::Truncated)?,
    ))
}

const _: () = assert!(std::mem::size_of::<HdxIoctlEnvelope>() == HDX_IOCTL_ENVELOPE_SIZE);
const _: () = assert!(HDX_IOCTL_ENVELOPE_SIZE == 16);
const _: () = assert!(HDX_GET_REQUEST_BUFFER_SIZE == 1_048_656);
const _: () = assert!(std::mem::size_of::<HdxVersionInfo>() == 40);
const _: () = assert!(std::mem::size_of::<HdxRequestHeader>() == HDX_PACKET_HEADER_SIZE);
const _: () = assert!(std::mem::size_of::<HdxCompletionHeader>() == HDX_PACKET_HEADER_SIZE);
const _: () = assert!(std::mem::size_of::<HdxDeviceConfig>() == 112);
const _: () = assert!(std::mem::size_of::<HdxDeviceState>() == 64);
const _: () = assert!(std::mem::size_of::<[u8; 32]>() == 32);
const _: () = assert!(HDX_MAX_REQUEST_DATA_BYTES == 1_048_576);
const _: () = assert!(HDX_PACKET_HEADER_SIZE == 64);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn service_ioctl_matches_miniport_process_service_irp() {
        // CTL_CODE(FILE_DEVICE_CONTROLLER=4, 0x040E, METHOD_BUFFERED=0,
        // FILE_READ_DATA|FILE_WRITE_DATA=3) == 0x0004D038.
        assert_eq!(HDX_SERVICE_IOCTL, 0x0004_D038);
        assert_eq!(
            HDX_SERVICE_IOCTL,
            ctl_code(
                HDX_FILE_DEVICE_CONTROLLER,
                HDX_IOCTL_SERVICE_FUNCTION,
                HDX_METHOD_BUFFERED,
                HDX_FILE_READ_WRITE_ACCESS,
            )
        );
        assert_eq!(HDX_FILE_DEVICE_CONTROLLER, 4);
        assert_eq!(HDX_IOCTL_SERVICE_FUNCTION, 0x040E);
        assert_eq!(HDX_FILE_READ_WRITE_ACCESS, 3);
        assert_eq!(HDX_HARDWARE_ID, "ROOT\\HYPERDRIVEVMD");
        assert_eq!(HDX_GLOBALROOT_PREFIX, "\\\\?\\GLOBALROOT");
        assert_eq!(HDX_GET_REQUEST_BUFFER_SIZE, 1_048_656);
    }

    #[test]
    fn ioctl_envelope_roundtrip_and_validation() {
        let envelope = HdxIoctlEnvelope::new(HDX_CMD_CONFIGURE_DEVICE, 112);
        assert_eq!(envelope.size, 128);
        assert_eq!(envelope.abi_version, HDX_ABI_VERSION);
        assert_eq!(envelope.command, HDX_CMD_CONFIGURE_DEVICE);
        assert_eq!(envelope.payload_len, 112);
        let encoded = envelope.encode();
        assert_eq!(encoded.len(), 16);
        assert_eq!(HdxIoctlEnvelope::decode(&encoded).unwrap(), envelope);
        assert_eq!(
            HdxIoctlEnvelope::decode(&encoded[..15]),
            Err(AbiError::Truncated)
        );

        let payload = [7u8; 112];
        let request = encode_ioctl_request(HDX_CMD_CONFIGURE_DEVICE, &payload);
        assert_eq!(&request[..16], &encoded);
        assert_eq!(&request[16..], &payload);
        let decoded = HdxIoctlEnvelope::decode(&request).unwrap();
        decoded
            .validate(request.len(), HDX_CMD_CONFIGURE_DEVICE)
            .unwrap();
        decoded.validate_command_payload().unwrap();

        // Size fields must agree with the buffer.
        let mut bad = decoded;
        bad.size += 1;
        assert!(matches!(
            bad.validate(request.len(), HDX_CMD_CONFIGURE_DEVICE),
            Err(AbiError::InvalidEnvelope(_))
        ));
        let mut bad = decoded;
        bad.payload_len -= 1;
        assert!(matches!(
            bad.validate(request.len(), HDX_CMD_CONFIGURE_DEVICE),
            Err(AbiError::InvalidEnvelope(_))
        ));
        assert!(matches!(
            decoded.validate(request.len() - 1, HDX_CMD_CONFIGURE_DEVICE),
            Err(AbiError::InvalidEnvelope(_))
        ));
        assert!(matches!(
            decoded.validate(8, HDX_CMD_CONFIGURE_DEVICE),
            Err(AbiError::InvalidEnvelope(_))
        ));
        let mut bad = decoded;
        bad.abi_version = 2;
        assert_eq!(
            bad.validate(request.len(), HDX_CMD_CONFIGURE_DEVICE),
            Err(AbiError::UnsupportedVersion(2))
        );
        assert_eq!(
            decoded.validate(request.len(), HDX_CMD_GET_VERSION),
            Err(AbiError::InvalidCommand(HDX_CMD_CONFIGURE_DEVICE))
        );
        let unknown = HdxIoctlEnvelope::new(99, 0);
        assert_eq!(unknown.validate(16, 99), Err(AbiError::InvalidCommand(99)));
        assert_eq!(
            unknown.validate_command_payload(),
            Err(AbiError::InvalidCommand(99))
        );
        assert!(!is_valid_command(0));
        assert!(!is_valid_command(6));
        assert!(is_valid_command(HDX_CMD_GET_VERSION));
        assert!(is_valid_command(HDX_CMD_CONFIGURE_DEVICE));

        // Command-specific request payload rules.
        for command in [
            HDX_CMD_GET_VERSION,
            HDX_CMD_GET_PENDING_REQUEST,
            HDX_CMD_QUERY_DEVICE_STATE,
        ] {
            HdxIoctlEnvelope::new(command, 0)
                .validate_command_payload()
                .unwrap();
            assert!(matches!(
                HdxIoctlEnvelope::new(command, 4).validate_command_payload(),
                Err(AbiError::InvalidPayloadLength(_))
            ));
        }
        for valid in [HDX_PACKET_HEADER_SIZE as u32, HDX_MAX_PACKET_SIZE as u32] {
            HdxIoctlEnvelope::new(HDX_CMD_COMPLETE_REQUEST, valid)
                .validate_command_payload()
                .unwrap();
        }
        for invalid in [0, 63, HDX_MAX_PACKET_SIZE as u32 + 1] {
            assert!(matches!(
                HdxIoctlEnvelope::new(HDX_CMD_COMPLETE_REQUEST, invalid).validate_command_payload(),
                Err(AbiError::InvalidPayloadLength(_))
            ));
        }
        HdxIoctlEnvelope::new(HDX_CMD_CONFIGURE_DEVICE, 112)
            .validate_command_payload()
            .unwrap();
        assert!(matches!(
            HdxIoctlEnvelope::new(HDX_CMD_CONFIGURE_DEVICE, 111).validate_command_payload(),
            Err(AbiError::InvalidPayloadLength(_))
        ));
    }

    #[test]
    fn ioctl_response_framing_and_helpers() {
        let version = HdxVersionInfo::v1().encode();
        let response = encode_ioctl_response(HDX_CMD_GET_VERSION, &version);
        assert_eq!(response.len(), HDX_IOCTL_ENVELOPE_SIZE + 40);
        let (envelope, payload) = decode_ioctl_response(HDX_CMD_GET_VERSION, &response).unwrap();
        assert_eq!(envelope.size, 56);
        assert_eq!(envelope.abi_version, HDX_ABI_VERSION);
        assert_eq!(envelope.command, HDX_CMD_GET_VERSION);
        assert_eq!(envelope.payload_len, 40);
        assert_eq!(payload, version.as_slice());

        // Wrong expected command is rejected.
        assert_eq!(
            decode_ioctl_response(HDX_CMD_QUERY_DEVICE_STATE, &response),
            Err(AbiError::InvalidCommand(HDX_CMD_GET_VERSION))
        );
        // Truncated buffers are rejected.
        assert_eq!(
            decode_ioctl_response(HDX_CMD_GET_VERSION, &response[..8]),
            Err(AbiError::Truncated)
        );
        assert!(matches!(
            decode_ioctl_response(HDX_CMD_GET_VERSION, &response[..response.len() - 1]),
            Err(AbiError::InvalidEnvelope(_))
        ));
        // Response payload length must match the command.
        let short_version = encode_ioctl_response(HDX_CMD_GET_VERSION, &version[..39]);
        assert!(matches!(
            decode_ioctl_response(HDX_CMD_GET_VERSION, &short_version),
            Err(AbiError::InvalidPayloadLength(_))
        ));
        let bad_complete = encode_ioctl_response(HDX_CMD_COMPLETE_REQUEST, &[0u8; 4]);
        assert!(matches!(
            decode_ioctl_response(HDX_CMD_COMPLETE_REQUEST, &bad_complete),
            Err(AbiError::InvalidPayloadLength(_))
        ));

        // Idle GET_PENDING_REQUEST has no payload; otherwise a request packet.
        let idle = encode_ioctl_response(HDX_CMD_GET_PENDING_REQUEST, &[]);
        let (_, payload) = decode_ioctl_response(HDX_CMD_GET_PENDING_REQUEST, &idle).unwrap();
        assert!(payload.is_empty());
        let packet = vec![0xa5u8; HDX_PACKET_HEADER_SIZE];
        let busy = encode_ioctl_response(HDX_CMD_GET_PENDING_REQUEST, &packet);
        let (_, payload) = decode_ioctl_response(HDX_CMD_GET_PENDING_REQUEST, &busy).unwrap();
        assert_eq!(payload, packet.as_slice());

        let empty_complete = encode_ioctl_response(HDX_CMD_COMPLETE_REQUEST, &[]);
        let (_, payload) =
            decode_ioctl_response(HDX_CMD_COMPLETE_REQUEST, &empty_complete).unwrap();
        assert!(payload.is_empty());
    }

    #[test]
    fn version_info_roundtrip_and_rejects_invalid_fields() {
        let info = HdxVersionInfo::v1();
        assert_eq!(info.driver_version_major, 0);
        assert_eq!(info.driver_version_minor, 3);
        assert_eq!(info.driver_version_patch, 0);
        assert_eq!(info.max_inflight, HDX_DRIVER_QUEUE_DEPTH);
        assert_eq!(info.max_inflight, 64);
        assert_ne!(info.capabilities & HDX_CAP_MULTI_QUEUE, 0);
        assert_eq!(info.capabilities, HDX_CAPABILITIES);
        let encoded = info.encode();
        assert_eq!(encoded.len(), 40);
        assert_eq!(HdxVersionInfo::decode(&encoded).unwrap(), info);
        let mut bad = encoded;
        bad[0..4].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(
            HdxVersionInfo::decode(&bad),
            Err(AbiError::UnsupportedVersion(2))
        );
        // Unknown capability bits are rejected.
        let mut bad_cap = info;
        bad_cap.capabilities |= 1 << 31;
        assert_eq!(
            bad_cap.validate(),
            Err(AbiError::InvalidFlags("version capabilities"))
        );
        let mut raw = encoded;
        raw[20..24].copy_from_slice(&bad_cap.capabilities.to_le_bytes());
        assert_eq!(
            HdxVersionInfo::decode(&raw),
            Err(AbiError::InvalidFlags("version capabilities"))
        );
        let mut reserved = encoded;
        reserved[24] = 1;
        assert_eq!(
            HdxVersionInfo::decode(&reserved),
            Err(AbiError::NonZeroReserved)
        );
        assert!(HdxVersionInfo::decode(&encoded[..39]).is_err());
    }

    #[test]
    fn write_request_packet_roundtrip() {
        let data = vec![0x5a; 8192];
        let header = HdxRequestHeader {
            abi_version: HDX_ABI_VERSION,
            header_size: HDX_PACKET_HEADER_SIZE as u32,
            total_size: (HDX_PACKET_HEADER_SIZE + data.len()) as u32,
            request_id: 7,
            opcode: HDX_OP_WRITE,
            flags: HDX_REQ_FLAG_FUA,
            lba: 42,
            block_count: 2,
            block_size: HDX_SUPPORTED_BLOCK_SIZE,
            payload_len: data.len() as u32,
            reserved0: 0,
            reserved1: 0,
            reserved2: 0,
        };
        let packet = header.encode_packet(&data);
        let (decoded, payload) = HdxRequestHeader::decode_packet(&packet).unwrap();
        assert_eq!(decoded, header);
        assert_eq!(payload, data.as_slice());

        let mut wrong_len = header;
        wrong_len.payload_len -= 1;
        wrong_len.total_size -= 1;
        assert!(matches!(
            wrong_len.validate(),
            Err(AbiError::InvalidPayloadLength(_))
        ));

        let mut bad_size = header;
        bad_size.block_count = HDX_MAX_REQUEST_BLOCKS + 1;
        bad_size.payload_len = bad_size.block_count * HDX_SUPPORTED_BLOCK_SIZE;
        bad_size.total_size = HDX_PACKET_HEADER_SIZE as u32 + bad_size.payload_len;
        assert!(matches!(
            bad_size.validate(),
            Err(AbiError::InvalidGeometry(_))
        ));

        // A write whose LBA range would wrap the 64-bit address space must be
        // rejected even when the payload length matches block_count.
        let overflow = HdxRequestHeader {
            lba: u64::MAX - 1,
            block_count: 2,
            payload_len: 2 * HDX_SUPPORTED_BLOCK_SIZE,
            total_size: HDX_PACKET_HEADER_SIZE as u32 + 2 * HDX_SUPPORTED_BLOCK_SIZE,
            ..header
        };
        assert!(matches!(
            overflow.validate(),
            Err(AbiError::InvalidGeometry(_))
        ));
        // The highest non-overflowing write range remains valid.
        let edge = HdxRequestHeader {
            lba: u64::MAX - 1,
            block_count: 1,
            payload_len: HDX_SUPPORTED_BLOCK_SIZE,
            total_size: HDX_PACKET_HEADER_SIZE as u32 + HDX_SUPPORTED_BLOCK_SIZE,
            ..header
        };
        edge.validate().unwrap();
    }

    #[test]
    fn read_flush_unmap_and_completion_validation() {
        let read = HdxRequestHeader {
            abi_version: HDX_ABI_VERSION,
            header_size: HDX_PACKET_HEADER_SIZE as u32,
            total_size: HDX_PACKET_HEADER_SIZE as u32,
            request_id: 1,
            opcode: HDX_OP_READ,
            flags: 0,
            lba: 0,
            block_count: 4,
            block_size: HDX_SUPPORTED_BLOCK_SIZE,
            payload_len: 0,
            reserved0: 0,
            reserved1: 0,
            reserved2: 0,
        };
        read.validate().unwrap();
        let read_packet = read.encode_packet(&[]);
        let (decoded, payload) = HdxRequestHeader::decode_packet(&read_packet).unwrap();
        assert_eq!(decoded, read);
        assert!(payload.is_empty());

        let flush = HdxRequestHeader {
            request_id: 2,
            opcode: HDX_OP_FLUSH,
            lba: 0,
            block_count: 0,
            block_size: 0,
            ..read
        };
        flush.validate().unwrap();
        let bad_flush = HdxRequestHeader { lba: 1, ..flush };
        assert!(bad_flush.validate().is_err());

        let unmap = HdxRequestHeader {
            request_id: 3,
            opcode: HDX_OP_UNMAP,
            lba: 5,
            block_count: 2,
            block_size: HDX_SUPPORTED_BLOCK_SIZE,
            ..read
        };
        unmap.validate().unwrap();

        let read_data = vec![0x33; 4 * 4096];
        let completion = HdxCompletionHeader {
            abi_version: HDX_ABI_VERSION,
            header_size: HDX_PACKET_HEADER_SIZE as u32,
            total_size: 0,
            request_id: 1,
            status: HDX_STATUS_SUCCESS,
            block_count: 4,
            payload_len: 0,
            reserved0: 0,
            lba: 0,
            committed_sequence: 0,
            reserved1: 0,
            reserved2: 0,
        };
        let packet = completion.encode_packet(&read_data);
        let (decoded, payload) = HdxCompletionHeader::decode_packet(&packet).unwrap();
        assert_eq!(decoded.payload_len as usize, read_data.len());
        assert_eq!(payload, read_data.as_slice());
        assert_eq!(decoded.block_count, 4);

        let error = HdxCompletionHeader::new(1, HDX_STATUS_IO_ERROR, 0);
        let packet = error.encode_packet(&[]);
        let (decoded, payload) = HdxCompletionHeader::decode_packet(&packet).unwrap();
        assert_eq!(decoded.status, HDX_STATUS_IO_ERROR);
        assert!(payload.is_empty());

        let bad_status = HdxCompletionHeader::new(1, 999, 0);
        assert_eq!(bad_status.validate(), Err(AbiError::UnknownStatus(999)));
    }

    #[test]
    fn device_config_and_state_roundtrip() {
        let config =
            HdxDeviceConfig::new(2048, false, b"HyperDrive", b"X Virtual Disk", b"HDX-1").unwrap();
        let encoded = config.encode();
        assert_eq!(encoded.len(), 112);
        assert_eq!(HdxDeviceConfig::decode(&encoded).unwrap(), config);
        let defaults = HdxDeviceConfig::defaults();
        defaults.validate().unwrap();
        assert_eq!(
            HdxDeviceConfig::decode(&defaults.encode()).unwrap(),
            defaults
        );
        assert!(HdxDeviceConfig::new(0, false, b"v", b"p", b"s").is_err());
        assert!(HdxDeviceConfig::new(64, false, b"v", b"p", b"").is_err());
        assert!(HdxDeviceConfig::new(64, false, b"12345678901234567", b"p", b"s").is_err());

        let state = HdxDeviceState {
            abi_version: HDX_ABI_VERSION,
            header_size: 64,
            block_size: HDX_SUPPORTED_BLOCK_SIZE,
            flags: 0,
            capacity_blocks: 2048,
            queue_depth: 3,
            in_flight: 1,
            completed_requests: 9,
            failed_requests: 1,
            reserved0: 0,
            reserved1: 0,
            reserved2: 0,
        };
        let encoded = state.encode();
        assert_eq!(HdxDeviceState::decode(&encoded).unwrap(), state);
        assert!(HdxDeviceState::decode(&encoded[..63]).is_err());
    }

    #[test]
    fn layout_matches_fixed_wire_sizes() {
        assert_eq!(std::mem::size_of::<HdxIoctlEnvelope>(), 16);
        assert_eq!(std::mem::size_of::<HdxVersionInfo>(), 40);
        assert_eq!(std::mem::size_of::<HdxRequestHeader>(), 64);
        assert_eq!(std::mem::size_of::<HdxCompletionHeader>(), 64);
        assert_eq!(std::mem::size_of::<HdxDeviceConfig>(), 112);
        assert_eq!(std::mem::size_of::<HdxDeviceState>(), 64);
        assert_eq!(std::mem::offset_of!(HdxIoctlEnvelope, command), 8);
        assert_eq!(std::mem::offset_of!(HdxIoctlEnvelope, payload_len), 12);
        assert_eq!(std::mem::offset_of!(HdxRequestHeader, lba), 24);
        assert_eq!(std::mem::offset_of!(HdxCompletionHeader, lba), 32);
        assert_eq!(std::mem::offset_of!(HdxDeviceConfig, vendor), 24);
        assert_eq!(std::mem::offset_of!(HdxDeviceConfig, serial), 72);
        assert_eq!(std::mem::offset_of!(HdxDeviceState, completed_requests), 32);
    }
}
