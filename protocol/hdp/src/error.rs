use std::fmt;

/// A structural protocol violation.
///
/// These errors describe malformed or unsupported wire data. They are
/// deliberately separate from HDP application error responses (see
/// [`crate::payload::ErrorPayload`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    BufferTooShort {
        needed: usize,
        actual: usize,
    },
    FrameTooLarge {
        len: usize,
        max: usize,
    },
    InvalidChunkSize {
        len: usize,
        max: usize,
    },
    BadMagic,
    UnsupportedVersion(u8),
    UnknownMessageType(u8),
    UnknownFlags(u16),
    BadHeaderLength(u16),
    NonZeroReserved,
    HeaderCrcMismatch {
        expected: u32,
        actual: u32,
    },
    PayloadCrcMismatch {
        expected: u32,
        actual: u32,
    },
    TrailingBytes(usize),
    InvalidField {
        field: &'static str,
        reason: &'static str,
    },
    InvalidFlags(&'static str),
    InvalidDirection,
    InvalidUtf8 {
        field: &'static str,
    },
    LengthOverflow,
    DecoderBufferFull,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BufferTooShort { needed, actual } => {
                write!(f, "buffer too short: need {needed} bytes, have {actual}")
            }
            Self::FrameTooLarge { len, max } => {
                write!(f, "frame too large: {len} bytes, limit {max}")
            }
            Self::InvalidChunkSize { len, max } => {
                write!(f, "decoder chunk too large: {len} bytes, limit {max}")
            }
            Self::BadMagic => f.write_str("bad HDP magic"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported HDP version {version}")
            }
            Self::UnknownMessageType(value) => {
                write!(f, "unknown HDP message type 0x{value:02x}")
            }
            Self::UnknownFlags(bits) => write!(f, "unknown HDP flags 0x{bits:04x}"),
            Self::BadHeaderLength(len) => write!(f, "bad HDP header length {len}"),
            Self::NonZeroReserved => f.write_str("reserved field is nonzero"),
            Self::HeaderCrcMismatch { expected, actual } => write!(
                f,
                "header CRC32C mismatch: expected 0x{expected:08x}, got 0x{actual:08x}"
            ),
            Self::PayloadCrcMismatch { expected, actual } => write!(
                f,
                "payload CRC32C mismatch: expected 0x{expected:08x}, got 0x{actual:08x}"
            ),
            Self::TrailingBytes(count) => write!(f, "{count} trailing byte(s) after frame"),
            Self::InvalidField { field, reason } => write!(f, "invalid field {field}: {reason}"),
            Self::InvalidFlags(reason) => write!(f, "invalid flag combination: {reason}"),
            Self::InvalidDirection => f.write_str("message flag direction does not match type"),
            Self::InvalidUtf8 { field } => write!(f, "invalid UTF-8 in field {field}"),
            Self::LengthOverflow => f.write_str("length arithmetic overflow"),
            Self::DecoderBufferFull => f.write_str("decoder buffer exceeded its bound"),
        }
    }
}

impl std::error::Error for ProtocolError {}

pub(crate) fn invalid(field: &'static str, reason: &'static str) -> ProtocolError {
    ProtocolError::InvalidField { field, reason }
}
