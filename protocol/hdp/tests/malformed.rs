#![allow(clippy::unwrap_used)]

use hdp::{
    decode_frame, encode_frame, AuthChallenge, BlockRead, BlockReadResponse, BlockWrite, Capacity,
    DeviceInfoResponse, ErrorPayload, Flags, FrameDecoder, Heartbeat, HeartbeatAck, Hello,
    HelloAck, MessageType, ProtocolError, RecoveryStatus, SessionOpen, SessionOpenAck, HEADER_LEN,
    MAX_FRAME_LEN, MAX_PAYLOAD_LEN,
};

fn sample_frame() -> Vec<u8> {
    let payload = Heartbeat {
        monotonic_ms: 1,
        queue_depth: 2,
    }
    .encode()
    .unwrap();
    encode_frame(MessageType::Heartbeat, Flags::REQUEST, 1, 2, 3, &payload).unwrap()
}

fn fix_header_crc(frame: &mut [u8]) {
    let mut header = [0u8; HEADER_LEN];
    header.copy_from_slice(&frame[..HEADER_LEN]);
    header[44..48].fill(0);
    let crc = crc32c::crc32c(&header);
    frame[44..48].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn every_truncation_is_rejected() {
    let frame = sample_frame();
    for cut in 0..frame.len() {
        assert!(
            decode_frame(&frame[..cut]).is_err(),
            "truncation at {cut} was accepted"
        );
    }
}

#[test]
fn trailing_bytes_are_rejected() {
    let mut frame = sample_frame();
    frame.push(0);
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::TrailingBytes(1))
    ));
}

#[test]
fn header_field_corruption_is_rejected() {
    let base = sample_frame();

    let mut frame = base.clone();
    frame[0] = b'X';
    fix_header_crc(&mut frame);
    assert!(matches!(decode_frame(&frame), Err(ProtocolError::BadMagic)));

    let mut frame = base.clone();
    frame[4] = 2;
    fix_header_crc(&mut frame);
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::UnsupportedVersion(2))
    ));

    let mut frame = base.clone();
    frame[5] = 0xfe;
    fix_header_crc(&mut frame);
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::UnknownMessageType(0xfe))
    ));

    let mut frame = base.clone();
    frame[6..8].copy_from_slice(&0x8000u16.to_le_bytes());
    fix_header_crc(&mut frame);
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::UnknownFlags(0x8000))
    ));

    let mut frame = base.clone();
    frame[6..8].copy_from_slice(&0x0003u16.to_le_bytes());
    fix_header_crc(&mut frame);
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::InvalidFlags(_))
    ));

    let mut frame = base.clone();
    frame[6..8].copy_from_slice(&0x0002u16.to_le_bytes());
    fix_header_crc(&mut frame);
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::InvalidDirection)
    ));

    let mut frame = base.clone();
    frame[8..10].copy_from_slice(&32u16.to_le_bytes());
    fix_header_crc(&mut frame);
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::BadHeaderLength(32))
    ));

    let mut frame = base.clone();
    frame[10] = 1;
    fix_header_crc(&mut frame);
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::NonZeroReserved)
    ));

    let mut frame = base.clone();
    frame[63] = 1;
    fix_header_crc(&mut frame);
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::NonZeroReserved)
    ));

    let mut frame = base.clone();
    frame[16] ^= 0x01;
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::HeaderCrcMismatch { .. })
    ));

    let mut frame = base.clone();
    frame[HEADER_LEN] ^= 0x01;
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::PayloadCrcMismatch { .. })
    ));

    let mut frame = base;
    frame[12..16].copy_from_slice(&(MAX_PAYLOAD_LEN + 1).to_le_bytes());
    assert!(matches!(
        decode_frame(&frame),
        Err(ProtocolError::FrameTooLarge { .. })
    ));
}

#[test]
fn single_byte_mutations_never_decode() {
    let frame = sample_frame();
    for position in 0..frame.len() {
        for mask in [0x01u8, 0x80, 0xff] {
            let mut mutated = frame.clone();
            mutated[position] ^= mask;
            assert!(
                decode_frame(&mutated).is_err(),
                "mutation at byte {position} with mask 0x{mask:02x} was accepted"
            );
        }
    }
}

#[test]
fn decoder_handles_every_split_and_multiple_frames() {
    let first = sample_frame();
    let second = encode_frame(MessageType::GetCapacity, Flags::REQUEST, 9, 9, 10, b"").unwrap();
    let expected_first = decode_frame(&first).unwrap();
    let expected_second = decode_frame(&second).unwrap();

    let mut joined = first.clone();
    joined.extend_from_slice(&second);
    let mut decoder = FrameDecoder::new();
    let frames = decoder.push(&joined).unwrap();
    assert_eq!(
        frames,
        vec![expected_first.clone(), expected_second.clone()]
    );
    assert_eq!(decoder.buffered_len(), 0);

    for split in 0..joined.len() {
        let mut decoder = FrameDecoder::new();
        let mut frames = decoder.push(&joined[..split]).unwrap();
        frames.extend(decoder.push(&joined[split..]).unwrap());
        assert_eq!(frames.len(), 2, "split at {split}");
        assert_eq!(frames[0], expected_first);
        assert_eq!(frames[1], expected_second);
        assert_eq!(decoder.buffered_len(), 0);
    }

    let mut decoder = FrameDecoder::new();
    let mut frames = Vec::new();
    for byte in &joined {
        frames.extend(decoder.push(&[*byte]).unwrap());
    }
    assert_eq!(frames, vec![expected_first, expected_second]);
}

#[test]
fn decoder_rejects_oversized_chunks_and_bad_prefixes() {
    let mut decoder = FrameDecoder::new();
    assert!(matches!(
        decoder.push(&vec![0u8; MAX_FRAME_LEN + 1]),
        Err(ProtocolError::InvalidChunkSize { .. })
    ));

    let mut decoder = FrameDecoder::new();
    assert!(matches!(
        decoder.push(b"BAD!"),
        Err(ProtocolError::BadMagic)
    ));

    let frame = sample_frame();
    let mut decoder = FrameDecoder::new();
    let frames = decoder.push(&frame[..HEADER_LEN]).unwrap();
    assert!(frames.is_empty());
    assert_eq!(decoder.buffered_len(), HEADER_LEN);
    let frames = decoder.push(&frame[HEADER_LEN..]).unwrap();
    assert_eq!(frames.len(), 1);
    decoder.clear();
    assert_eq!(decoder.buffered_len(), 0);
}

#[test]
fn typed_payload_semantics_are_validated() {
    assert!(Hello {
        min_version: 0,
        max_version: 1,
        max_payload: 1024,
        features: 0,
        client_nonce: [0; 16],
        device_name: String::new(),
    }
    .encode()
    .is_err());
    assert!(Hello {
        min_version: 2,
        max_version: 1,
        max_payload: 1024,
        features: 0,
        client_nonce: [0; 16],
        device_name: String::new(),
    }
    .encode()
    .is_err());
    assert!(Hello {
        min_version: 1,
        max_version: 1,
        max_payload: 100,
        features: 0,
        client_nonce: [0; 16],
        device_name: String::new(),
    }
    .encode()
    .is_err());

    assert!(HelloAck {
        selected_version: 2,
        status: 0,
        server_features: 0,
        max_payload: 1024,
        server_nonce: [0; 16],
        device_name: String::new(),
    }
    .encode()
    .is_err());

    assert!(AuthChallenge {
        method: 99,
        challenge: [0; 32],
    }
    .encode()
    .is_err());

    assert!(SessionOpen {
        flags: 0x8000,
        client_id: 1,
        client_name: String::new(),
    }
    .encode()
    .is_err());

    assert!(SessionOpenAck {
        status: 0,
        session_flags: 0,
        assigned_session_id: 1,
        max_payload: 1024,
        max_inflight: 0,
        max_request_blocks: 1,
        block_size: 4096,
    }
    .encode()
    .is_err());
    assert!(SessionOpenAck {
        status: 0,
        session_flags: 0,
        assigned_session_id: 1,
        max_payload: 1024,
        max_inflight: 1,
        max_request_blocks: 1,
        block_size: 1000,
    }
    .encode()
    .is_err());

    assert!(DeviceInfoResponse {
        info_version: 2,
        block_size: 512,
        total_blocks: 1,
        max_request_blocks: 1,
        capabilities: 0,
        read_only: false,
        vendor: String::new(),
        model: String::new(),
        serial: String::new(),
        firmware: String::new(),
    }
    .encode()
    .is_err());
    assert!(DeviceInfoResponse {
        info_version: 1,
        block_size: 512,
        total_blocks: 0,
        max_request_blocks: 1,
        capabilities: 0,
        read_only: false,
        vendor: String::new(),
        model: String::new(),
        serial: String::new(),
        firmware: String::new(),
    }
    .encode()
    .is_err());
    assert!(DeviceInfoResponse {
        info_version: 1,
        block_size: 512,
        total_blocks: 1,
        max_request_blocks: 1,
        capabilities: 0x8000,
        read_only: false,
        vendor: String::new(),
        model: String::new(),
        serial: String::new(),
        firmware: String::new(),
    }
    .encode()
    .is_err());

    assert!(Capacity {
        total_blocks: 10,
        allocated_blocks: 11,
        block_size: 512,
        max_request_blocks: 1,
        capabilities: 0,
    }
    .encode()
    .is_err());

    assert!(BlockRead {
        lba: 0,
        block_count: 0,
        flags: 0,
    }
    .encode()
    .is_err());
    assert!(BlockRead {
        lba: u64::MAX,
        block_count: 1,
        flags: 0,
    }
    .encode()
    .is_err());

    assert!(BlockReadResponse {
        lba: 0,
        block_count: 1,
        status: 0,
        data: Vec::new(),
    }
    .encode()
    .is_err());
    assert!(BlockReadResponse {
        lba: 0,
        block_count: 1,
        status: 1,
        data: vec![1; 512],
    }
    .encode()
    .is_err());

    assert!(BlockWrite {
        lba: 0,
        block_count: 1,
        flags: 0,
        data: Vec::new(),
    }
    .encode()
    .is_err());
    assert!(BlockWrite {
        lba: 0,
        block_count: 1,
        flags: 0x8000,
        data: vec![1; 512],
    }
    .encode()
    .is_err());

    assert!(ErrorPayload {
        code: 1,
        severity: 0,
        retry_after_ms: 0,
        detail: 0,
        message: String::new(),
    }
    .encode()
    .is_err());
    assert!(ErrorPayload {
        code: 1,
        severity: 1,
        retry_after_ms: 0,
        detail: 0,
        message: "x".repeat(513),
    }
    .encode()
    .is_err());

    assert!(HeartbeatAck {
        echoed_ms: 0,
        server_queue_depth: 0,
        health_flags: 0x8000,
        server_monotonic_ms: 0,
    }
    .encode()
    .is_err());

    assert!(RecoveryStatus {
        state: 4,
        journal_entries: 0,
        last_committed_sequence: 0,
        replay_start_lba: 0,
        replay_block_count: 0,
    }
    .encode()
    .is_err());
}

#[test]
fn encoded_payload_tampering_is_detected() {
    let encoded = BlockWrite {
        lba: 1,
        block_count: 1,
        flags: 0,
        data: vec![7; 512],
    }
    .encode()
    .unwrap();
    let mut tampered = encoded;
    tampered[24] ^= 0xff;
    assert!(matches!(
        BlockWrite::decode(&tampered),
        Err(ProtocolError::PayloadCrcMismatch { .. })
    ));

    let mut hello = Hello {
        min_version: 1,
        max_version: 1,
        max_payload: 1024,
        features: 0,
        client_nonce: [0; 16],
        device_name: "a".to_owned(),
    }
    .encode()
    .unwrap();
    let last = hello.len() - 1;
    hello[last] = 0xff;
    assert!(matches!(
        Hello::decode(&hello),
        Err(ProtocolError::InvalidUtf8 { .. })
    ));

    let mut hello = Hello {
        min_version: 1,
        max_version: 1,
        max_payload: 1024,
        features: 0,
        client_nonce: [0; 16],
        device_name: String::new(),
    }
    .encode()
    .unwrap();
    hello[28] = 1;
    assert!(matches!(
        Hello::decode(&hello),
        Err(ProtocolError::NonZeroReserved)
    ));

    let mut session = SessionOpen {
        flags: 0,
        client_id: 1,
        client_name: "x".to_owned(),
    }
    .encode()
    .unwrap();
    let last = session.len() - 1;
    session[last] = 1;
    assert!(matches!(
        SessionOpen::decode(&session),
        Err(ProtocolError::NonZeroReserved)
    ));

    let encoded = BlockRead {
        lba: 0,
        block_count: 1,
        flags: 0,
    }
    .encode()
    .unwrap();
    let mut trailing = encoded;
    trailing.push(0);
    assert!(matches!(
        BlockRead::decode(&trailing),
        Err(ProtocolError::TrailingBytes(1))
    ));
}
