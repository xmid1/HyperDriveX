//! Blocking HDP frame I/O over any `Read`/`Write` byte stream.
//!
//! The HDP session engines are sans-I/O. This small adapter keeps the stream
//! decoder buffered across partial reads and timeouts so callers can reuse a
//! TLS stream for both frame I/O and timer polling.

#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read, Write};

use hdp::{Frame, FrameDecoder, ProtocolError};

const READ_CHUNK: usize = 16 * 1024;

/// Error returned while reading or writing HDP frames.
#[derive(Debug)]
pub enum FrameIoError {
    Io(io::Error),
    Protocol(ProtocolError),
    Truncated,
}

impl fmt::Display for FrameIoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "frame I/O error: {error}"),
            Self::Protocol(error) => write!(formatter, "frame protocol error: {error}"),
            Self::Truncated => formatter.write_str("stream ended inside a partial HDP frame"),
        }
    }
}

impl std::error::Error for FrameIoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Protocol(error) => Some(error),
            Self::Truncated => None,
        }
    }
}

impl From<io::Error> for FrameIoError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ProtocolError> for FrameIoError {
    fn from(error: ProtocolError) -> Self {
        Self::Protocol(error)
    }
}

/// Buffered stream-to-frame adapter. The inner reader stays borrowed so the
/// caller can continue to write frames on the same full-duplex stream.
#[derive(Debug, Default)]
pub struct FrameReader {
    decoder: FrameDecoder,
    queue: VecDeque<Frame>,
}

impl FrameReader {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads until one complete frame is available. Returns `Ok(None)` only on
    /// a clean EOF at a frame boundary. A timeout or `WouldBlock` is returned as
    /// `FrameIoError::Io` without losing partially buffered bytes.
    pub fn read_frame<R: Read>(&mut self, reader: &mut R) -> Result<Option<Frame>, FrameIoError> {
        if let Some(frame) = self.queue.pop_front() {
            return Ok(Some(frame));
        }
        let mut buffer = [0_u8; READ_CHUNK];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => {
                    return if self.decoder.buffered_len() == 0 {
                        Ok(None)
                    } else {
                        Err(FrameIoError::Truncated)
                    };
                }
                Ok(length) => {
                    let frames = self.decoder.push(&buffer[..length])?;
                    self.queue.extend(frames);
                    if let Some(frame) = self.queue.pop_front() {
                        return Ok(Some(frame));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(FrameIoError::Io(error)),
            }
        }
    }
}

/// Encodes and writes one frame. The caller controls flushing/buffering.
pub fn write_frame<W: Write>(writer: &mut W, frame: &Frame) -> Result<(), FrameIoError> {
    let encoded = frame.encode()?;
    writer.write_all(&encoded)?;
    Ok(())
}

/// Writes a sequence of frames in order.
pub fn write_frames<W: Write>(writer: &mut W, frames: &[Frame]) -> Result<(), FrameIoError> {
    for frame in frames {
        write_frame(writer, frame)?;
    }
    Ok(())
}
