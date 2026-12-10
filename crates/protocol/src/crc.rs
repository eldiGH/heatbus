//! Modbus CRC-16: reflected polynomial 0xA001, initial value 0xFFFF,
//! transmitted **low byte first** (the only little-endian field in Modbus).

const TABLE: [u16; 256] = table();

const fn table() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i: u16 = 0;
    while i < 256 {
        let mut c = i;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 };
            bit += 1;
        }
        t[i as usize] = c;
        i += 1;
    }
    t
}

/// The CRC of `data`, to be sent low byte first.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFF_u16;
    for &b in data {
        // The low byte of the CRC indexes the table.
        let [low, _] = crc.to_le_bytes();
        crc = (crc >> 8) ^ TABLE[usize::from(low ^ b)];
    }
    crc
}

/// Whether `frame` ends in a valid CRC over the bytes before it.
pub fn check(frame: &[u8]) -> bool {
    match frame.len().checked_sub(2) {
        Some(n) if n > 0 => crc16(&frame[..n]).to_le_bytes() == frame[n..],
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_value_of_the_catalogue() {
        // CRC-16/MODBUS check value.
        assert_eq!(crc16(b"123456789"), 0x4B37);
    }

    #[test]
    fn classic_read_request() {
        // "Read 10 holding registers from 0 at unit 1": 01 03 00 00 00 0A C5 CD
        let frame = [0x01, 0x03, 0x00, 0x00, 0x00, 0x0A, 0xC5, 0xCD];
        assert_eq!(crc16(&frame[..6]).to_le_bytes(), [0xC5, 0xCD]);
        assert!(check(&frame));
        let mut bad = frame;
        bad[3] ^= 1;
        assert!(!check(&bad));
    }

    #[test]
    fn too_short_never_checks() {
        assert!(!check(&[]));
        assert!(!check(&[0xFF, 0xFF]));
    }
}
