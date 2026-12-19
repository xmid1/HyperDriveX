#![no_main]

use hdp::payload::{
    AuthChallenge, AuthResponse, BlockDeallocate, BlockDeallocateResponse, BlockRead,
    BlockReadResponse, BlockWrite, BlockWriteResponse, Cancel, CancelAck, Capacity,
    DeviceInfoResponse, Disconnect, ErrorPayload, Flush, FlushResponse, Heartbeat, HeartbeatAck,
    Hello, HelloAck, RecoveryComplete, RecoveryStatus, SessionClose, SessionCloseAck, SessionOpen,
    SessionOpenAck, SessionReset, SessionResetAck,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((selector, payload)) = data.split_first() else {
        return;
    };
    let _ = match selector % 28 {
        0 => Hello::decode(payload).map(drop),
        1 => HelloAck::decode(payload).map(drop),
        2 => AuthChallenge::decode(payload).map(drop),
        3 => AuthResponse::decode(payload).map(drop),
        4 => SessionOpen::decode(payload).map(drop),
        5 => SessionOpenAck::decode(payload).map(drop),
        6 => DeviceInfoResponse::decode(payload).map(drop),
        7 => Capacity::decode(payload).map(drop),
        8 => BlockRead::decode(payload).map(drop),
        9 => BlockReadResponse::decode(payload).map(drop),
        10 => BlockWrite::decode(payload).map(drop),
        11 => BlockWriteResponse::decode(payload).map(drop),
        12 => BlockDeallocate::decode(payload).map(drop),
        13 => BlockDeallocateResponse::decode(payload).map(drop),
        14 => Flush::decode(payload).map(drop),
        15 => FlushResponse::decode(payload).map(drop),
        16 => Heartbeat::decode(payload).map(drop),
        17 => HeartbeatAck::decode(payload).map(drop),
        18 => ErrorPayload::decode(payload).map(drop),
        19 => Cancel::decode(payload).map(drop),
        20 => CancelAck::decode(payload).map(drop),
        21 => SessionClose::decode(payload).map(drop),
        22 => SessionCloseAck::decode(payload).map(drop),
        23 => SessionReset::decode(payload).map(drop),
        24 => SessionResetAck::decode(payload).map(drop),
        25 => RecoveryStatus::decode(payload).map(drop),
        26 => RecoveryComplete::decode(payload).map(drop),
        _ => Disconnect::decode(payload).map(drop),
    };
});
