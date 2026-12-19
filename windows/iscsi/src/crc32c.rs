//! CRC-32C (Castagnoli) used by iSCSI header and data digests.
//!
//! The reflected algorithm below matches the RFC 3385 test vectors. On the
//! wire the 32-bit result is transmitted least-significant byte first (i.e.
//! the reflected CRC register value in little-endian byte order), which is
//! what RFC 7143 section 13.1 describes as mapping the x^31 coefficient to
//! bit 7 of the lowest-numbered digest byte.

const POLYNOMIAL: u32 = 0x82F6_3B78;

const fn make_table() -> [u32; 256] {
    let mut table = [0_u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut crc = index as u32;
        let mut bit = 0;
        while bit < 8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ POLYNOMIAL;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
}

static TABLE: [u32; 256] = make_table();

/// Computes the standard CRC-32C checksum of `data`.
#[must_use]
pub fn crc32c(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in data {
        let index = ((crc ^ u32::from(byte)) & 0xFF) as usize;
        crc = (crc >> 8) ^ TABLE[index];
    }
    crc ^ 0xFFFF_FFFF
}

/// Returns the four digest bytes for `data` in iSCSI wire order.
#[must_use]
pub fn digest_bytes(data: &[u8]) -> [u8; 4] {
    crc32c(data).to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3385_vectors_match() {
        assert_eq!(crc32c(&[0_u8; 32]), 0x8A91_36AA);
        assert_eq!(crc32c(&[0xFF_u8; 32]), 0x62A8_AB43);
        let incrementing: Vec<u8> = (0..32).collect();
        assert_eq!(crc32c(&incrementing), 0x46DD_794E);
    }

    #[test]
    fn standard_check_value_and_wire_order() {
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
        assert_eq!(digest_bytes(b"123456789"), [0x83, 0x92, 0x06, 0xE3]);
        assert_eq!(crc32c(&[]), 0);
    }

    #[test]
    fn incremental_append_matches_single_buffer() {
        let data: Vec<u8> = (0..=255).cycle().take(4096).collect();
        let split = 1337;
        let whole = crc32c(&data);
        let mut crc = 0xFFFF_FFFF_u32;
        for &byte in &data[..split] {
            let index = ((crc ^ u32::from(byte)) & 0xFF) as usize;
            crc = (crc >> 8) ^ TABLE[index];
        }
        for &byte in &data[split..] {
            let index = ((crc ^ u32::from(byte)) & 0xFF) as usize;
            crc = (crc >> 8) ^ TABLE[index];
        }
        assert_eq!(crc ^ 0xFFFF_FFFF, whole);
    }
}
