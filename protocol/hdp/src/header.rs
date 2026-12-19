use crate::error::{invalid, ProtocolError};
use crate::message::{Flags, MessageType};
use crate::{MAGIC, MAX_PAYLOAD_LEN, PROTOCOL_VERSION};

/// Fixed HDP v1 header size in bytes.
pub const HEADER_LEN: usize = 64;

const OFFSET_MAGIC: usize = 0;
const OFFSET_VERSION: usize = 4;
const OFFSET_MESSAGE_TYPE: usize = 5;
const OFFSET_FLAGS: usize = 6;
const OFFSET_HEADER_LEN: usize = 8;
const OFFSET_RESERVED0: usize = 10;
const OFFSET_PAYLOAD_LEN: usize = 12;
const OFFSET_REQUEST_ID: usize = 16;
const OFFSET_SESSION_ID: usize = 24;
const OFFSET_SEQUENCE: usize = 32;
const OFFSET_PAYLOAD_CRC: usize = 40;
const OFFSET_HEADER_CRC: usize = 44;
const OFFSET_RESERVED1: usize = 48;

/// Decoded HDP frame header.
///
/// The magic, header length, header CRC, and reserved fields are validated
/// during decoding and are therefore not stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub version: u8,
    pub message_type: MessageType,
    pub flags: Flags,
    pub payload_len: u32,
    pub request_id: u64,
    pub session_id: u64,
    pub sequence: u64,
    pub payload_crc32c: u32,
}

impl Header {
    /// Constructs a header after validating type, flags, and payload bounds.
    pub fn new(
        message_type: MessageType,
        flags: Flags,
        request_id: u64,
        session_id: u64,
        sequence: u64,
        payload_len: u32,
        payload_crc32c: u32,
    ) -> Result<Self, ProtocolError> {
        flags.validate_for(message_type.direction())?;
        if payload_len > MAX_PAYLOAD_LEN {
            return Err(ProtocolError::FrameTooLarge {
                len: HEADER_LEN + payload_len as usize,
                max: HEADER_LEN + MAX_PAYLOAD_LEN as usize,
            });
        }
        Ok(Self {
            version: PROTOCOL_VERSION,
            message_type,
            flags,
            payload_len,
            request_id,
            session_id,
            sequence,
            payload_crc32c,
        })
    }

    /// Constructs a header for a concrete payload and computes its CRC32C.
    pub fn from_payload(
        message_type: MessageType,
        flags: Flags,
        request_id: u64,
        session_id: u64,
        sequence: u64,
        payload: &[u8],
    ) -> Result<Self, ProtocolError> {
        let len = u32::try_from(payload.len()).map_err(|_| ProtocolError::LengthOverflow)?;
        Self::new(
            message_type,
            flags,
            request_id,
            session_id,
            sequence,
            len,
            crc32c::crc32c(payload),
        )
    }

    /// Encodes the header and validates that `payload` matches its metadata.
    pub fn encode(&self, payload: &[u8]) -> Result<[u8; HEADER_LEN], ProtocolError> {
        self.validate_static()?;
        if self.payload_len as usize != payload.len() {
            return Err(invalid(
                "payload_len",
                "header payload length does not match payload",
            ));
        }
        let payload_crc = crc32c::crc32c(payload);
        if payload_crc != self.payload_crc32c {
            return Err(ProtocolError::PayloadCrcMismatch {
                expected: self.payload_crc32c,
                actual: payload_crc,
            });
        }

        let mut out = [0u8; HEADER_LEN];
        out[OFFSET_MAGIC..OFFSET_MAGIC + 4].copy_from_slice(&MAGIC);
        out[OFFSET_VERSION] = self.version;
        out[OFFSET_MESSAGE_TYPE] = self.message_type.as_u8();
        put_u16(&mut out, OFFSET_FLAGS, self.flags.bits());
        put_u16(
            &mut out,
            OFFSET_HEADER_LEN,
            u16::try_from(HEADER_LEN).map_err(|_| ProtocolError::LengthOverflow)?,
        );
        put_u32(&mut out, OFFSET_PAYLOAD_LEN, self.payload_len);
        put_u64(&mut out, OFFSET_REQUEST_ID, self.request_id);
        put_u64(&mut out, OFFSET_SESSION_ID, self.session_id);
        put_u64(&mut out, OFFSET_SEQUENCE, self.sequence);
        put_u32(&mut out, OFFSET_PAYLOAD_CRC, self.payload_crc32c);
        // header CRC is computed over the header with its own field zeroed.
        let header_crc = crc32c::crc32c(&out);
        put_u32(&mut out, OFFSET_HEADER_CRC, header_crc);
        Ok(out)
    }

    /// Decodes exactly one 64-byte header.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < HEADER_LEN {
            return Err(ProtocolError::BufferTooShort {
                needed: HEADER_LEN,
                actual: bytes.len(),
            });
        }
        if bytes.len() > HEADER_LEN {
            return Err(ProtocolError::TrailingBytes(bytes.len() - HEADER_LEN));
        }

        if bytes[OFFSET_MAGIC..OFFSET_MAGIC + 4] != MAGIC {
            return Err(ProtocolError::BadMagic);
        }
        let version = bytes[OFFSET_VERSION];
        if version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(version));
        }
        let raw_message_type = bytes[OFFSET_MESSAGE_TYPE];
        let message_type = MessageType::from_u8(raw_message_type)
            .ok_or(ProtocolError::UnknownMessageType(raw_message_type))?;
        let raw_flags = get_u16(bytes, OFFSET_FLAGS);
        let flags = Flags::from_bits(raw_flags).ok_or(ProtocolError::UnknownFlags(raw_flags))?;

        let header_len = get_u16(bytes, OFFSET_HEADER_LEN);
        if header_len != HEADER_LEN as u16 {
            return Err(ProtocolError::BadHeaderLength(header_len));
        }

        if get_u16(bytes, OFFSET_RESERVED0) != 0
            || bytes[OFFSET_RESERVED1..HEADER_LEN].iter().any(|&b| b != 0)
        {
            return Err(ProtocolError::NonZeroReserved);
        }

        let payload_len = get_u32(bytes, OFFSET_PAYLOAD_LEN);
        if payload_len > MAX_PAYLOAD_LEN {
            return Err(ProtocolError::FrameTooLarge {
                len: HEADER_LEN + payload_len as usize,
                max: HEADER_LEN + MAX_PAYLOAD_LEN as usize,
            });
        }

        let stored_header_crc = get_u32(bytes, OFFSET_HEADER_CRC);
        let mut crc_view = [0u8; HEADER_LEN];
        crc_view.copy_from_slice(&bytes[..HEADER_LEN]);
        crc_view[OFFSET_HEADER_CRC..OFFSET_HEADER_CRC + 4].fill(0);
        let actual_header_crc = crc32c::crc32c(&crc_view);
        if stored_header_crc != actual_header_crc {
            return Err(ProtocolError::HeaderCrcMismatch {
                expected: stored_header_crc,
                actual: actual_header_crc,
            });
        }

        flags.validate_for(message_type.direction())?;

        Ok(Self {
            version,
            message_type,
            flags,
            payload_len,
            request_id: get_u64(bytes, OFFSET_REQUEST_ID),
            session_id: get_u64(bytes, OFFSET_SESSION_ID),
            sequence: get_u64(bytes, OFFSET_SEQUENCE),
            payload_crc32c: get_u32(bytes, OFFSET_PAYLOAD_CRC),
        })
    }

    fn validate_static(&self) -> Result<(), ProtocolError> {
        if self.version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.version));
        }
        self.flags.validate_for(self.message_type.direction())?;
        if self.payload_len > MAX_PAYLOAD_LEN {
            return Err(ProtocolError::FrameTooLarge {
                len: HEADER_LEN + self.payload_len as usize,
                max: HEADER_LEN + MAX_PAYLOAD_LEN as usize,
            });
        }
        Ok(())
    }
}

fn get_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn get_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
