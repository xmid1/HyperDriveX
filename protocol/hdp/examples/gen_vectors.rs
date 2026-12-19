//! Generates the checked-in, language-neutral HDP v1 test vectors.
//!
//! Run with: cargo run -p hdp --example gen_vectors > protocol/test_vectors/hdp_v1_vectors.json

use hdp::{
    encode_frame, AuthChallenge, AuthResponse, BlockDeallocate, BlockDeallocateResponse, BlockRead,
    BlockReadResponse, BlockWrite, BlockWriteResponse, Cancel, CancelAck, Capacity,
    DeviceInfoResponse, Disconnect, ErrorPayload, Flags, Flush, FlushResponse, Heartbeat,
    HeartbeatAck, Hello, HelloAck, MessageType, RecoveryComplete, RecoveryStatus, SessionClose,
    SessionCloseAck, SessionOpen, SessionOpenAck, SessionReset, SessionResetAck,
};

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

struct Vector {
    name: &'static str,
    message_type: MessageType,
    request_id: u64,
    session_id: u64,
    sequence: u64,
    frame: Vec<u8>,
}

#[allow(clippy::too_many_arguments)]
fn add(
    vectors: &mut Vec<Vector>,
    name: &'static str,
    message_type: MessageType,
    flags: Flags,
    request_id: u64,
    session_id: u64,
    sequence: u64,
    payload: &[u8],
) -> Result<(), Box<dyn std::error::Error>> {
    let frame = encode_frame(
        message_type,
        flags,
        request_id,
        session_id,
        sequence,
        payload,
    )?;
    vectors.push(Vector {
        name,
        message_type,
        request_id,
        session_id,
        sequence,
        frame,
    });
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut vectors = Vec::new();

    let heartbeat = Heartbeat {
        monotonic_ms: 1_234_567,
        queue_depth: 7,
    }
    .encode()?;
    add(
        &mut vectors,
        "heartbeat_request",
        MessageType::Heartbeat,
        Flags::REQUEST,
        1,
        0,
        1,
        &heartbeat,
    )?;

    let heartbeat_ack = HeartbeatAck {
        echoed_ms: 1_234_567,
        server_queue_depth: 3,
        health_flags: 0,
        server_monotonic_ms: 1_234_580,
    }
    .encode()?;
    add(
        &mut vectors,
        "heartbeat_ack",
        MessageType::HeartbeatAck,
        Flags::RESPONSE,
        1,
        0,
        2,
        &heartbeat_ack,
    )?;

    let hello = Hello {
        min_version: 1,
        max_version: 1,
        max_payload: 4 * 1024 * 1024,
        features: 0,
        client_nonce: [0x11; 16],
        device_name: "HyperDrive Desktop".to_owned(),
    }
    .encode()?;
    add(
        &mut vectors,
        "hello_request",
        MessageType::Hello,
        Flags::REQUEST,
        10,
        0,
        3,
        &hello,
    )?;

    let hello_ack = HelloAck {
        selected_version: 1,
        status: 0,
        server_features: 0,
        max_payload: 4 * 1024 * 1024,
        server_nonce: [0x22; 16],
        device_name: "HyperDrive Mobile".to_owned(),
    }
    .encode()?;
    add(
        &mut vectors,
        "hello_ack",
        MessageType::HelloAck,
        Flags::RESPONSE,
        10,
        0,
        4,
        &hello_ack,
    )?;

    let auth_challenge = AuthChallenge {
        method: 1,
        challenge: [0x33; 32],
    }
    .encode()?;
    add(
        &mut vectors,
        "auth_challenge",
        MessageType::AuthChallenge,
        Flags::RESPONSE,
        11,
        0,
        5,
        &auth_challenge,
    )?;

    let auth_response = AuthResponse {
        method: 1,
        proof: [0x44; 32],
    }
    .encode()?;
    add(
        &mut vectors,
        "auth_response",
        MessageType::AuthResponse,
        Flags::REQUEST,
        11,
        0,
        6,
        &auth_response,
    )?;

    let session_open = SessionOpen {
        flags: 0,
        client_id: 0x0102_0304_0506_0708,
        client_name: "DESKTOP-TEST".to_owned(),
    }
    .encode()?;
    add(
        &mut vectors,
        "session_open_request",
        MessageType::SessionOpen,
        Flags::REQUEST,
        12,
        0,
        7,
        &session_open,
    )?;

    let session_open_ack = SessionOpenAck {
        status: 0,
        session_flags: 0,
        assigned_session_id: 0x1122_3344_5566_7788,
        max_payload: 4 * 1024 * 1024,
        max_inflight: 64,
        max_request_blocks: 1024,
        block_size: 4096,
    }
    .encode()?;
    add(
        &mut vectors,
        "session_open_ack",
        MessageType::SessionOpenAck,
        Flags::RESPONSE,
        12,
        0,
        8,
        &session_open_ack,
    )?;

    let device_info = DeviceInfoResponse {
        info_version: 1,
        block_size: 4096,
        total_blocks: 1_048_576,
        max_request_blocks: 1024,
        capabilities: 0x0013,
        read_only: false,
        vendor: "HyperDrive".to_owned(),
        model: "Mobile Block Store".to_owned(),
        serial: "HDX-TEST-0001".to_owned(),
        firmware: "0.1.0".to_owned(),
    }
    .encode()?;
    add(
        &mut vectors,
        "device_info_response",
        MessageType::DeviceInfoResponse,
        Flags::RESPONSE,
        13,
        0x1122_3344_5566_7788,
        9,
        &device_info,
    )?;

    let capacity = Capacity {
        total_blocks: 1_048_576,
        allocated_blocks: 4096,
        block_size: 4096,
        max_request_blocks: 1024,
        capabilities: 0x0013,
    }
    .encode()?;
    add(
        &mut vectors,
        "capacity_response",
        MessageType::Capacity,
        Flags::RESPONSE,
        14,
        0x1122_3344_5566_7788,
        10,
        &capacity,
    )?;

    let read = BlockRead {
        lba: 2048,
        block_count: 8,
        flags: 0x0001,
    }
    .encode()?;
    add(
        &mut vectors,
        "block_read_request",
        MessageType::BlockRead,
        Flags::REQUEST,
        15,
        0x1122_3344_5566_7788,
        11,
        &read,
    )?;

    let read_response = BlockReadResponse {
        lba: 2048,
        block_count: 1,
        status: 0,
        data: vec![0xab; 512],
    }
    .encode()?;
    add(
        &mut vectors,
        "block_read_response",
        MessageType::BlockReadResponse,
        Flags::RESPONSE,
        15,
        0x1122_3344_5566_7788,
        12,
        &read_response,
    )?;

    let write = BlockWrite {
        lba: 4096,
        block_count: 1,
        flags: 0x0001,
        data: (0..512).map(|index| (index & 0xff) as u8).collect(),
    }
    .encode()?;
    add(
        &mut vectors,
        "block_write_request",
        MessageType::BlockWrite,
        Flags::REQUEST,
        16,
        0x1122_3344_5566_7788,
        13,
        &write,
    )?;

    let write_response = BlockWriteResponse {
        lba: 4096,
        block_count: 1,
        status: 0,
        journal_sequence: 42,
    }
    .encode()?;
    add(
        &mut vectors,
        "block_write_response",
        MessageType::BlockWriteResponse,
        Flags::RESPONSE,
        16,
        0x1122_3344_5566_7788,
        14,
        &write_response,
    )?;

    let deallocate = BlockDeallocate {
        lba: 8192,
        block_count: 16,
    }
    .encode()?;
    add(
        &mut vectors,
        "block_deallocate_request",
        MessageType::BlockDeallocate,
        Flags::REQUEST,
        17,
        0x1122_3344_5566_7788,
        15,
        &deallocate,
    )?;

    let deallocate_response = BlockDeallocateResponse {
        lba: 8192,
        block_count: 16,
        status: 0,
    }
    .encode()?;
    add(
        &mut vectors,
        "block_deallocate_response",
        MessageType::BlockDeallocateResponse,
        Flags::RESPONSE,
        17,
        0x1122_3344_5566_7788,
        16,
        &deallocate_response,
    )?;

    let flush = Flush {
        transaction_id: 0x0102_0304,
    }
    .encode()?;
    add(
        &mut vectors,
        "flush_request",
        MessageType::Flush,
        Flags::REQUEST,
        18,
        0x1122_3344_5566_7788,
        17,
        &flush,
    )?;

    let flush_response = FlushResponse {
        transaction_id: 0x0102_0304,
        status: 0,
        committed_sequence: 43,
    }
    .encode()?;
    add(
        &mut vectors,
        "flush_response",
        MessageType::FlushResponse,
        Flags::RESPONSE,
        18,
        0x1122_3344_5566_7788,
        18,
        &flush_response,
    )?;

    let error = ErrorPayload {
        code: 161,
        severity: 2,
        retry_after_ms: 0,
        detail: 0,
        message: "block checksum mismatch".to_owned(),
    }
    .encode()?;
    add(
        &mut vectors,
        "error_response",
        MessageType::Error,
        Flags::RESPONSE,
        19,
        0x1122_3344_5566_7788,
        19,
        &error,
    )?;

    let cancel = Cancel {
        target_request_id: 15,
        reason: 1,
    }
    .encode()?;
    add(
        &mut vectors,
        "cancel_request",
        MessageType::Cancel,
        Flags::REQUEST,
        20,
        0x1122_3344_5566_7788,
        20,
        &cancel,
    )?;

    let cancel_ack = CancelAck {
        target_request_id: 15,
        status: 0,
    }
    .encode()?;
    add(
        &mut vectors,
        "cancel_ack",
        MessageType::CancelAck,
        Flags::RESPONSE,
        20,
        0x1122_3344_5566_7788,
        21,
        &cancel_ack,
    )?;

    let close = SessionClose { reason: 1 }.encode()?;
    add(
        &mut vectors,
        "session_close_request",
        MessageType::SessionClose,
        Flags::REQUEST,
        21,
        0x1122_3344_5566_7788,
        22,
        &close,
    )?;

    let close_ack = SessionCloseAck { status: 0 }.encode()?;
    add(
        &mut vectors,
        "session_close_ack",
        MessageType::SessionCloseAck,
        Flags::RESPONSE,
        21,
        0x1122_3344_5566_7788,
        23,
        &close_ack,
    )?;

    let reset = SessionReset {
        last_committed_sequence: 43,
    }
    .encode()?;
    add(
        &mut vectors,
        "session_reset_request",
        MessageType::SessionReset,
        Flags::REQUEST,
        22,
        0x1122_3344_5566_7788,
        24,
        &reset,
    )?;

    let reset_ack = SessionResetAck {
        status: 0,
        last_committed_sequence: 43,
    }
    .encode()?;
    add(
        &mut vectors,
        "session_reset_ack",
        MessageType::SessionResetAck,
        Flags::RESPONSE,
        22,
        0x1122_3344_5566_7788,
        25,
        &reset_ack,
    )?;

    let recovery_status = RecoveryStatus {
        state: 0,
        journal_entries: 0,
        last_committed_sequence: 43,
        replay_start_lba: 0,
        replay_block_count: 0,
    }
    .encode()?;
    add(
        &mut vectors,
        "recovery_status",
        MessageType::RecoveryStatus,
        Flags::RESPONSE,
        23,
        0x1122_3344_5566_7788,
        26,
        &recovery_status,
    )?;

    let recovery_complete = RecoveryComplete {
        status: 0,
        recovered_transactions: 0,
        last_committed_sequence: 43,
    }
    .encode()?;
    add(
        &mut vectors,
        "recovery_complete",
        MessageType::RecoveryComplete,
        Flags::RESPONSE,
        23,
        0x1122_3344_5566_7788,
        27,
        &recovery_complete,
    )?;

    let disconnect = Disconnect { reason: 1 }.encode()?;
    add(
        &mut vectors,
        "disconnect",
        MessageType::Disconnect,
        Flags::REQUEST,
        24,
        0x1122_3344_5566_7788,
        28,
        &disconnect,
    )?;

    println!("{{");
    println!("  \"spec\": \"HDP v1\",");
    println!("  \"endianness\": \"little\",");
    println!("  \"generated_by\": \"protocol/hdp/examples/gen_vectors.rs\",");
    println!("  \"note\": \"Frames are complete wire images including the 64-byte header.\",");
    println!("  \"vectors\": [");
    for (index, vector) in vectors.iter().enumerate() {
        println!("    {{");
        println!("      \"name\": \"{}\",", vector.name);
        println!("      \"message_type\": {},", vector.message_type.as_u8());
        println!("      \"request_id\": {},", vector.request_id);
        println!("      \"session_id\": {},", vector.session_id);
        println!("      \"sequence\": {},", vector.sequence);
        println!("      \"frame_hex\": \"{}\"", hex(&vector.frame));
        if index + 1 == vectors.len() {
            println!("    }}");
        } else {
            println!("    }},");
        }
    }
    println!("  ]");
    println!("}}");
    Ok(())
}
