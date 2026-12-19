use crate::error::{invalid, ProtocolError};
use crate::header::{Header, HEADER_LEN};
use crate::message::{Flags, MessageType};
use crate::{MAGIC, MAX_PAYLOAD_LEN, PROTOCOL_VERSION};

/// Maximum complete HDP frame size: fixed header plus maximum payload.
pub const MAX_FRAME_LEN: usize = HEADER_LEN + MAX_PAYLOAD_LEN as usize;

/// A complete, validated HDP frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub header: Header,
    pub payload: Vec<u8>,
}

impl Frame {
    /// Creates a frame and computes the payload CRC32C.
    pub fn new(
        message_type: MessageType,
        flags: Flags,
        request_id: u64,
        session_id: u64,
        sequence: u64,
        payload: Vec<u8>,
    ) -> Result<Self, ProtocolError> {
        let header = Header::from_payload(
            message_type,
            flags,
            request_id,
            session_id,
            sequence,
            &payload,
        )?;
        Ok(Self { header, payload })
    }

    /// Creates a frame from a typed payload.
    pub fn from_typed(
        message_type: MessageType,
        flags: Flags,
        request_id: u64,
        session_id: u64,
        sequence: u64,
        payload: &[u8],
    ) -> Result<Self, ProtocolError> {
        Self::new(
            message_type,
            flags,
            request_id,
            session_id,
            sequence,
            payload.to_vec(),
        )
    }

    /// Encodes this frame, revalidating all metadata and CRCs.
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        if self.payload.len() > MAX_PAYLOAD_LEN as usize {
            return Err(ProtocolError::FrameTooLarge {
                len: HEADER_LEN + self.payload.len(),
                max: MAX_FRAME_LEN,
            });
        }
        let encoded_header = self.header.encode(&self.payload)?;
        let mut out = Vec::with_capacity(HEADER_LEN + self.payload.len());
        out.extend_from_slice(&encoded_header);
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    /// Decodes and validates one complete frame.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < HEADER_LEN {
            return Err(ProtocolError::BufferTooShort {
                needed: HEADER_LEN,
                actual: bytes.len(),
            });
        }
        let header = Header::decode(&bytes[..HEADER_LEN])?;
        let expected_len = HEADER_LEN
            .checked_add(header.payload_len as usize)
            .ok_or(ProtocolError::LengthOverflow)?;
        if bytes.len() < expected_len {
            return Err(ProtocolError::BufferTooShort {
                needed: expected_len,
                actual: bytes.len(),
            });
        }
        if bytes.len() > expected_len {
            return Err(ProtocolError::TrailingBytes(bytes.len() - expected_len));
        }
        let payload = &bytes[HEADER_LEN..expected_len];
        let actual_crc = crc32c::crc32c(payload);
        if actual_crc != header.payload_crc32c {
            return Err(ProtocolError::PayloadCrcMismatch {
                expected: header.payload_crc32c,
                actual: actual_crc,
            });
        }
        Ok(Self {
            header,
            payload: payload.to_vec(),
        })
    }
}

/// Convenience encoder for one frame.
pub fn encode_frame(
    message_type: MessageType,
    flags: Flags,
    request_id: u64,
    session_id: u64,
    sequence: u64,
    payload: &[u8],
) -> Result<Vec<u8>, ProtocolError> {
    Frame::from_typed(
        message_type,
        flags,
        request_id,
        session_id,
        sequence,
        payload,
    )?
    .encode()
}

/// Convenience decoder for one complete frame.
pub fn decode_frame(bytes: &[u8]) -> Result<Frame, ProtocolError> {
    Frame::decode(bytes)
}

/// Incremental stream-to-frame decoder.
///
/// HDP is record framed. The transport supplies arbitrary byte chunks; this
/// decoder buffers at most one incomplete frame plus the supplied chunk.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
}

impl FrameDecoder {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of bytes held for the next incomplete frame.
    #[must_use]
    pub fn buffered_len(&self) -> usize {
        self.buffer.len()
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
    }

    /// Appends bytes and returns every complete frame now available.
    ///
    /// A single input chunk must not exceed [`MAX_FRAME_LEN`]. Transports
    /// should use 64 KiB reads; this bound exists to prevent unbounded memory
    /// consumption from a single call.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Frame>, ProtocolError> {
        if chunk.len() > MAX_FRAME_LEN {
            return Err(ProtocolError::InvalidChunkSize {
                len: chunk.len(),
                max: MAX_FRAME_LEN,
            });
        }
        self.buffer.extend_from_slice(chunk);

        let mut frames = Vec::new();
        while let Some(total_len) = peek_total_len(&self.buffer)? {
            if self.buffer.len() < total_len {
                break;
            }
            let remainder = self.buffer.split_off(total_len);
            let frame_bytes = std::mem::replace(&mut self.buffer, remainder);
            frames.push(Frame::decode(&frame_bytes)?);
        }

        if self.buffer.len() > MAX_FRAME_LEN {
            return Err(ProtocolError::DecoderBufferFull);
        }
        Ok(frames)
    }
}

/// Returns the total length of the frame at the front of `prefix`, when the
/// fixed header fields needed for that decision are present.
fn peek_total_len(prefix: &[u8]) -> Result<Option<usize>, ProtocolError> {
    if prefix.is_empty() {
        return Ok(None);
    }
    if prefix.len() < MAGIC.len() {
        if prefix[..prefix.len()] != MAGIC[..prefix.len()] {
            return Err(ProtocolError::BadMagic);
        }
        return Ok(None);
    }
    if prefix[..MAGIC.len()] != MAGIC {
        return Err(ProtocolError::BadMagic);
    }
    if prefix.len() < 5 {
        return Ok(None);
    }
    if prefix[4] != PROTOCOL_VERSION {
        return Err(ProtocolError::UnsupportedVersion(prefix[4]));
    }
    if prefix.len() < 10 {
        return Ok(None);
    }
    let header_len = u16::from_le_bytes([prefix[8], prefix[9]]);
    if header_len != HEADER_LEN as u16 {
        return Err(ProtocolError::BadHeaderLength(header_len));
    }
    if prefix.len() < 16 {
        return Ok(None);
    }
    let payload_len = u32::from_le_bytes([prefix[12], prefix[13], prefix[14], prefix[15]]);
    if payload_len > MAX_PAYLOAD_LEN {
        return Err(ProtocolError::FrameTooLarge {
            len: HEADER_LEN + payload_len as usize,
            max: MAX_FRAME_LEN,
        });
    }
    let total_len = HEADER_LEN + payload_len as usize;
    if total_len < HEADER_LEN {
        return Err(invalid("payload_len", "frame length overflow"));
    }
    Ok(Some(total_len))
}
