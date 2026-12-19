#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(frame) = hdp::decode_frame(data) {
        let encoded = frame.encode().expect("a decoded frame must encode");
        assert_eq!(encoded, data, "a valid frame must round-trip byte-for-byte");
    }
});
