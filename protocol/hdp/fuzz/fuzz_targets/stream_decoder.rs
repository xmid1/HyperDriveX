#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let split = data
        .first()
        .map_or(0, |byte| *byte as usize % (data.len() + 1));
    let mut decoder = hdp::FrameDecoder::new();
    let _ = decoder.push(&data[..split]);
    let _ = decoder.push(&data[split..]);
    let _ = decoder.buffered_len();
    decoder.clear();
});
