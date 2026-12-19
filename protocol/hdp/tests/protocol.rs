#![allow(clippy::unwrap_used)]

use hdp::{
    decode_frame, encode_frame, BlockDeallocate, BlockDeallocateResponse, BlockRead,
    BlockReadResponse, BlockWrite, BlockWriteResponse, Capacity, DeviceInfoResponse, ErrorPayload,
    Flags, Flush, FlushResponse, Frame, Heartbeat, HeartbeatAck, Hello, HelloAck, MessageType,
    SessionOpen, SessionOpenAck, HEADER_LEN,
};

#[test]
fn crc32c_known_answer_is_used_for_payloads() {
    let frame = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST,
        1,
        0,
        1,
        b"123456789".to_vec(),
    )
    .unwrap();
    assert_eq!(frame.header.payload_crc32c, 0xE306_9283);
}

#[test]
fn frame_roundtrip_preserves_metadata_and_payload() {
    let payload = Heartbeat {
        monotonic_ms: 99,
        queue_depth: 4,
    }
    .encode()
    .unwrap();
    let frame = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST | Flags::URGENT,
        0x0102_0304,
        0x0506_0708,
        9,
        payload,
    )
    .unwrap();

    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), HEADER_LEN + frame.payload.len());
    let decoded = decode_frame(&bytes).unwrap();
    assert_eq!(decoded, frame);
    assert_eq!(decoded.header.message_type, MessageType::Heartbeat);
    assert_eq!(decoded.header.request_id, 0x0102_0304);
    assert_eq!(decoded.header.session_id, 0x0506_0708);
    assert_eq!(decoded.header.sequence, 9);
    assert!(decoded.header.flags.contains(Flags::URGENT));
    assert!(decoded.header.flags.contains(Flags::REQUEST));
    assert_eq!(decoded.encode().unwrap(), bytes);
}

#[test]
fn direction_flag_rules_are_enforced() {
    assert!(Frame::new(
        MessageType::Heartbeat,
        Flags::RESPONSE,
        1,
        0,
        1,
        vec![0; 16]
    )
    .is_err());
    assert!(Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST | Flags::RESPONSE,
        1,
        0,
        1,
        vec![0; 16]
    )
    .is_err());
    assert!(Frame::new(MessageType::Heartbeat, Flags::NONE, 1, 0, 1, vec![0; 16]).is_err());
    assert!(Frame::new(
        MessageType::HeartbeatAck,
        Flags::RESPONSE | Flags::RETRANSMIT,
        1,
        0,
        1,
        vec![0; 24]
    )
    .is_err());
    assert!(Frame::new(
        MessageType::HeartbeatAck,
        Flags::RESPONSE | Flags::URGENT,
        1,
        0,
        1,
        vec![0; 24]
    )
    .is_err());
    assert!(Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST | Flags::RETRANSMIT,
        1,
        0,
        1,
        vec![0; 16]
    )
    .is_ok());
    assert!(Frame::new(MessageType::Error, Flags::RESPONSE, 1, 0, 1, vec![0; 20]).is_ok());
}

#[test]
fn remains_compatible_with_a_verified_handshake_payload() {
    let hello = Hello {
        min_version: 1,
        max_version: 1,
        max_payload: 4 * 1024 * 1024,
        features: 0,
        client_nonce: [7; 16],
        device_name: "desktop".to_owned(),
    };
    let encoded = hello.encode().unwrap();
    assert_eq!(Hello::decode(&encoded).unwrap(), hello);

    let ack = HelloAck {
        selected_version: 1,
        status: 0,
        server_features: 0,
        max_payload: 64 * 1024,
        server_nonce: [8; 16],
        device_name: "mobile".to_owned(),
    };
    let encoded = ack.encode().unwrap();
    assert_eq!(HelloAck::decode(&encoded).unwrap(), ack);
}

#[test]
fn typed_payloads_roundtrip() {
    let hello = Hello {
        min_version: 1,
        max_version: 2,
        max_payload: 1024 * 1024,
        features: 0xffff_ffff,
        client_nonce: [1; 16],
        device_name: "workstation".to_owned(),
    };
    assert_eq!(Hello::decode(&hello.encode().unwrap()).unwrap(), hello);

    let session = SessionOpen {
        flags: 0,
        client_id: 42,
        client_name: "pc".to_owned(),
    };
    assert_eq!(
        SessionOpen::decode(&session.encode().unwrap()).unwrap(),
        session
    );

    let ack = SessionOpenAck {
        status: 0,
        session_flags: 0,
        assigned_session_id: 7,
        max_payload: 1024 * 1024,
        max_inflight: 32,
        max_request_blocks: 256,
        block_size: 4096,
    };
    assert_eq!(SessionOpenAck::decode(&ack.encode().unwrap()).unwrap(), ack);

    let info = DeviceInfoResponse {
        info_version: 1,
        block_size: 4096,
        total_blocks: 1_000_000,
        max_request_blocks: 256,
        capabilities: 0x0013,
        read_only: false,
        vendor: "HyperDrive".to_owned(),
        model: "Test".to_owned(),
        serial: "SER".to_owned(),
        firmware: "1".to_owned(),
    };
    assert_eq!(
        DeviceInfoResponse::decode(&info.encode().unwrap()).unwrap(),
        info
    );

    let capacity = Capacity {
        total_blocks: 1000,
        allocated_blocks: 100,
        block_size: 512,
        max_request_blocks: 16,
        capabilities: 0x0003,
    };
    assert_eq!(
        Capacity::decode(&capacity.encode().unwrap()).unwrap(),
        capacity
    );

    let read = BlockRead {
        lba: 10,
        block_count: 8,
        flags: 1,
    };
    assert_eq!(BlockRead::decode(&read.encode().unwrap()).unwrap(), read);

    let read_response = BlockReadResponse {
        lba: 10,
        block_count: 1,
        status: 0,
        data: vec![0x5a; 512],
    };
    assert_eq!(
        BlockReadResponse::decode(&read_response.encode().unwrap()).unwrap(),
        read_response
    );

    let write = BlockWrite {
        lba: 20,
        block_count: 1,
        flags: 1,
        data: vec![0x5a; 512],
    };
    assert_eq!(BlockWrite::decode(&write.encode().unwrap()).unwrap(), write);

    let write_response = BlockWriteResponse {
        lba: 20,
        block_count: 1,
        status: 0,
        journal_sequence: 77,
    };
    assert_eq!(
        BlockWriteResponse::decode(&write_response.encode().unwrap()).unwrap(),
        write_response
    );

    let deallocate = BlockDeallocate {
        lba: 100,
        block_count: 32,
    };
    assert_eq!(
        BlockDeallocate::decode(&deallocate.encode().unwrap()).unwrap(),
        deallocate
    );

    let deallocate_ack = BlockDeallocateResponse {
        lba: 100,
        block_count: 32,
        status: 0,
    };
    assert_eq!(
        BlockDeallocateResponse::decode(&deallocate_ack.encode().unwrap()).unwrap(),
        deallocate_ack
    );

    let flush = Flush {
        transaction_id: 123,
    };
    assert_eq!(Flush::decode(&flush.encode().unwrap()).unwrap(), flush);

    let flush_ack = FlushResponse {
        transaction_id: 123,
        status: 0,
        committed_sequence: 456,
    };
    assert_eq!(
        FlushResponse::decode(&flush_ack.encode().unwrap()).unwrap(),
        flush_ack
    );

    let heartbeat = Heartbeat {
        monotonic_ms: 5,
        queue_depth: 2,
    };
    assert_eq!(
        Heartbeat::decode(&heartbeat.encode().unwrap()).unwrap(),
        heartbeat
    );

    let heartbeat_ack = HeartbeatAck {
        echoed_ms: 5,
        server_queue_depth: 1,
        health_flags: 0,
        server_monotonic_ms: 6,
    };
    assert_eq!(
        HeartbeatAck::decode(&heartbeat_ack.encode().unwrap()).unwrap(),
        heartbeat_ack
    );

    let error = ErrorPayload {
        code: 161,
        severity: 2,
        retry_after_ms: 10,
        detail: 3,
        message: "integrity failure".to_owned(),
    };
    assert_eq!(
        ErrorPayload::decode(&error.encode().unwrap()).unwrap(),
        error
    );
}

#[test]
fn encoder_revalidates_inconsistent_frame_metadata() {
    let mut frame = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST,
        1,
        1,
        1,
        BlockWrite {
            lba: 0,
            block_count: 1,
            flags: 0,
            data: vec![1; 512],
        }
        .encode()
        .unwrap(),
    )
    .unwrap();
    frame.payload[0] ^= 0xff;
    assert!(frame.encode().is_err());
}

#[test]
fn encode_frame_helper_roundtrips() {
    let bytes = encode_frame(MessageType::GetCapacity, Flags::REQUEST, 9, 9, 9, b"").unwrap();
    let frame = decode_frame(&bytes).unwrap();
    assert_eq!(frame.header.message_type, MessageType::GetCapacity);
    assert!(frame.payload.is_empty());
}
