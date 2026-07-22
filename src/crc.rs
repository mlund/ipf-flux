// SPDX-License-Identifier: BSD-3-Clause
//! The reflected CRC-32 that validates IPF record headers and DATA payloads.

/// Reflected CRC-32 (polynomial `0xEDB88320`, init/final `0xFFFFFFFF`) — the standard IEEE/zlib
/// CRC that validates every IPF record header and DATA payload. IPF stores the CRC of a record
/// with the record's own 4-byte CRC field zeroed, so callers zero those bytes before hashing.
pub(super) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            // Reflected: shift right, conditionally XOR the reversed polynomial. `& mask` is a
            // branchless "if lsb set": (crc & 1).wrapping_neg() is 0xFFFFFFFF or 0.
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc // final XOR with 0xFFFFFFFF
}

#[cfg(test)]
mod tests {
    use super::*;

    // Published CRC-32/ISO-HDLC check values (independent oracle — not recomputed our way):
    //   ""                                            -> 0x00000000
    //   "123456789"  (the canonical CRC check word)   -> 0xCBF43926
    //   "The quick brown fox jumps over the lazy dog" -> 0x414FA339
    #[test]
    fn crc32_matches_published_check_values() {
        assert_eq!(crc32(b""), 0x0000_0000);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(
            crc32(b"The quick brown fox jumps over the lazy dog"),
            0x414F_A339
        );
    }
}
