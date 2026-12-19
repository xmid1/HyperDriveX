#![allow(clippy::unwrap_used)]

use std::io::{self, Read};

use hdp::{Flags, Frame, MessageType};
use hyperdrive_hdp_io::{write_frame, FrameIoError, FrameReader};

fn frame(message_type: MessageType, sequence: u64) -> Frame {
    Frame::new(message_type, Flags::REQUEST, 1, sequence, 7, vec![1, 2, 3]).unwrap()
}

struct ChunkedReader {
    data: Vec<u8>,
    offset: usize,
    step: usize,
}

impl Read for ChunkedReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.offset >= self.data.len() {
            return Ok(0);
        }
        let length = self
            .step
            .min(buffer.len())
            .min(self.data.len() - self.offset);
        buffer[..length].copy_from_slice(&self.data[self.offset..self.offset + length]);
        self.offset += length;
        Ok(length)
    }
}

#[test]
fn writes_and_reads_multiple_fragmented_frames_in_order() {
    let frames = [
        frame(MessageType::Hello, 1),
        frame(MessageType::SessionOpen, 2),
    ];
    let mut encoded = Vec::new();
    for frame in &frames {
        write_frame(&mut encoded, frame).unwrap();
    }
    let mut reader = FrameReader::new();
    let mut source = ChunkedReader {
        data: encoded,
        offset: 0,
        step: 1,
    };
    assert_eq!(
        reader.read_frame(&mut source).unwrap(),
        Some(frames[0].clone())
    );
    assert_eq!(
        reader.read_frame(&mut source).unwrap(),
        Some(frames[1].clone())
    );
    assert_eq!(reader.read_frame(&mut source).unwrap(), None);
}

#[test]
fn truncated_frame_is_an_error_and_timeout_preserves_state() {
    let frames = [frame(MessageType::Hello, 1)];
    let encoded = frames[0].encode().unwrap();
    let mut reader = FrameReader::new();

    struct TimeoutThenData<'a> {
        chunks: Vec<&'a [u8]>,
        index: usize,
    }
    impl Read for TimeoutThenData<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.index >= self.chunks.len() {
                return Ok(0);
            }
            let chunk = self.chunks[self.index];
            self.index += 1;
            if chunk.is_empty() {
                return Err(io::Error::new(io::ErrorKind::WouldBlock, "timeout"));
            }
            buffer[..chunk.len()].copy_from_slice(chunk);
            Ok(chunk.len())
        }
    }

    let split = encoded.len() / 2;
    let mut source = TimeoutThenData {
        chunks: vec![&encoded[..split], &[], &encoded[split..]],
        index: 0,
    };
    assert!(matches!(
        reader.read_frame(&mut source),
        Err(FrameIoError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock
    ));
    assert_eq!(
        reader.read_frame(&mut source).unwrap(),
        Some(frames[0].clone())
    );

    let mut truncated = Vec::new();
    write_frame(&mut truncated, &frames[0]).unwrap();
    let mut partial = ChunkedReader {
        data: truncated[..truncated.len() - 1].to_vec(),
        offset: 0,
        step: 5,
    };
    assert!(matches!(
        reader.read_frame(&mut partial),
        Err(FrameIoError::Truncated)
    ));
}
