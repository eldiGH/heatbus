//! CRC-32 (IEEE 802.3: reflected, polynomial 0x04C11DB7, initial and final
//! value all ones), the checksum of the journal's records. Modbus's CRC-16
//! guards a frame of a few hundred bytes on a wire; a record in flash
//! wants the longer one.

/// The table for one byte at a time, computed at compile time.
const TABLE: [u32; 256] = table();

const fn table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut i: u32 = 0;
    while i < 256 {
        let mut c = i;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            bit += 1;
        }
        table[i as usize] = c;
        i += 1;
    }
    table
}

/// The CRC-32 of `bytes`.
pub const fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    let mut i = 0;
    while i < bytes.len() {
        let [low, ..] = crc.to_le_bytes();
        crc = TABLE[(low ^ bytes[i]) as usize] ^ (crc >> 8);
        i += 1;
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_value_is_the_standards() {
        assert_eq!(checksum(b"123456789"), 0xCBF4_3926);
        assert_eq!(checksum(b""), 0);
    }
}
