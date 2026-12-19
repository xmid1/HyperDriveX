#![allow(clippy::unwrap_used)]

use hdp::{
    decode_frame, AuthChallenge, AuthResponse, BlockDeallocate, BlockDeallocateResponse, BlockRead,
    BlockReadResponse, BlockWrite, BlockWriteResponse, Cancel, CancelAck, Capacity,
    DeviceInfoResponse, Disconnect, ErrorPayload, Flush, FlushResponse, Heartbeat, HeartbeatAck,
    Hello, HelloAck, MessageType, RecoveryComplete, RecoveryStatus, SessionClose, SessionCloseAck,
    SessionOpen, SessionOpenAck, SessionReset, SessionResetAck,
};

fn from_hex(value: &str) -> Vec<u8> {
    assert!(value.len().is_multiple_of(2), "odd-length hex");
    let mut out = Vec::with_capacity(value.len() / 2);
    let bytes = value.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16).unwrap();
        let low = (pair[1] as char).to_digit(16).unwrap();
        out.push(((high << 4) | low) as u8);
    }
    out
}

fn to_hex(value: &[u8]) -> String {
    let mut out = String::with_capacity(value.len() * 2);
    for byte in value {
        use std::fmt::Write as _;
        write!(&mut out, "{byte:02x}").unwrap();
    }
    out
}

fn validate_typed_payload(message_type: MessageType, payload: &[u8]) {
    match message_type {
        MessageType::Hello => {
            Hello::decode(payload).unwrap();
        }
        MessageType::HelloAck => {
            HelloAck::decode(payload).unwrap();
        }
        MessageType::AuthChallenge => {
            AuthChallenge::decode(payload).unwrap();
        }
        MessageType::AuthResponse => {
            AuthResponse::decode(payload).unwrap();
        }
        MessageType::SessionOpen => {
            SessionOpen::decode(payload).unwrap();
        }
        MessageType::SessionOpenAck => {
            SessionOpenAck::decode(payload).unwrap();
        }
        MessageType::DeviceInfoResponse => {
            DeviceInfoResponse::decode(payload).unwrap();
        }
        MessageType::Capacity => {
            Capacity::decode(payload).unwrap();
        }
        MessageType::BlockRead => {
            BlockRead::decode(payload).unwrap();
        }
        MessageType::BlockReadResponse => {
            BlockReadResponse::decode(payload).unwrap();
        }
        MessageType::BlockWrite => {
            BlockWrite::decode(payload).unwrap();
        }
        MessageType::BlockWriteResponse => {
            BlockWriteResponse::decode(payload).unwrap();
        }
        MessageType::BlockDeallocate => {
            BlockDeallocate::decode(payload).unwrap();
        }
        MessageType::BlockDeallocateResponse => {
            BlockDeallocateResponse::decode(payload).unwrap();
        }
        MessageType::Flush => {
            Flush::decode(payload).unwrap();
        }
        MessageType::FlushResponse => {
            FlushResponse::decode(payload).unwrap();
        }
        MessageType::Heartbeat => {
            Heartbeat::decode(payload).unwrap();
        }
        MessageType::HeartbeatAck => {
            HeartbeatAck::decode(payload).unwrap();
        }
        MessageType::Error => {
            ErrorPayload::decode(payload).unwrap();
        }
        MessageType::Cancel => {
            Cancel::decode(payload).unwrap();
        }
        MessageType::CancelAck => {
            CancelAck::decode(payload).unwrap();
        }
        MessageType::SessionClose => {
            SessionClose::decode(payload).unwrap();
        }
        MessageType::SessionCloseAck => {
            SessionCloseAck::decode(payload).unwrap();
        }
        MessageType::SessionReset => {
            SessionReset::decode(payload).unwrap();
        }
        MessageType::SessionResetAck => {
            SessionResetAck::decode(payload).unwrap();
        }
        MessageType::RecoveryStatus => {
            RecoveryStatus::decode(payload).unwrap();
        }
        MessageType::RecoveryComplete => {
            RecoveryComplete::decode(payload).unwrap();
        }
        MessageType::Disconnect => {
            Disconnect::decode(payload).unwrap();
        }
        MessageType::DeviceInfo | MessageType::GetCapacity | MessageType::RecoveryQuery => {
            assert!(payload.is_empty(), "query payloads must be empty");
        }
    }
}

#[test]
fn checked_in_vectors_decode_and_reencode_byte_for_byte() {
    let document = include_str!("../../test_vectors/hdp_v1_vectors.json");
    let parsed: serde_json::Value = serde_json::from_str(document).unwrap();
    assert_eq!(parsed["spec"], "HDP v1");
    let vectors = parsed["vectors"].as_array().unwrap();
    assert!(vectors.len() >= 20, "expected a broad vector set");

    for vector in vectors {
        let name = vector["name"].as_str().unwrap();
        let frame_hex = vector["frame_hex"].as_str().unwrap();
        let expected_type = vector["message_type"].as_u64().unwrap() as u8;
        let expected_request_id = vector["request_id"].as_u64().unwrap();
        let expected_session_id = vector["session_id"].as_u64().unwrap();
        let expected_sequence = vector["sequence"].as_u64().unwrap();

        let bytes = from_hex(frame_hex);
        let frame = match decode_frame(&bytes) {
            Ok(frame) => frame,
            Err(error) => panic!("vector {name} failed to decode: {error}"),
        };

        assert_eq!(frame.header.message_type.as_u8(), expected_type, "{name}");
        assert_eq!(frame.header.request_id, expected_request_id, "{name}");
        assert_eq!(frame.header.session_id, expected_session_id, "{name}");
        assert_eq!(frame.header.sequence, expected_sequence, "{name}");
        assert_eq!(
            frame.payload.len() as u32,
            frame.header.payload_len,
            "{name}"
        );

        validate_typed_payload(frame.header.message_type, &frame.payload);

        let reencoded = frame.encode().unwrap();
        assert_eq!(
            to_hex(&reencoded),
            frame_hex,
            "vector {name} did not re-encode byte-for-byte"
        );
    }
}
