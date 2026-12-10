//! What Sensirion's sensors (SHT4x, SCD4x, SGP41) share: 16-bit commands,
//! and data as big-endian words each followed by a CRC-8 (polynomial 0x31,
//! initial 0xFF).

use crate::{Fault, MAX_WRITE, Transaction};

/// The CRC-8 of a word's two bytes.
pub(crate) const fn crc(bytes: [u8; 2]) -> u8 {
    let mut crc: u8 = 0xFF;
    let mut i = 0;
    while i < bytes.len() {
        crc ^= bytes[i];
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x80 == 0 { crc << 1 } else { (crc << 1) ^ 0x31 };
            bit += 1;
        }
        i += 1;
    }
    crc
}

/// A word as it goes on the bus: big-endian, then its CRC.
pub(crate) const fn word(w: u16) -> [u8; 3] {
    let [high, low] = w.to_be_bytes();
    [high, low, crc([high, low])]
}

/// A command without arguments.
pub(crate) const fn command(address: u8, code: u16) -> Transaction {
    Transaction::write(address, &code.to_be_bytes())
}

/// A command followed by its argument words.
pub(crate) const fn command_with(address: u8, code: u16, args: &[u16]) -> Transaction {
    let mut bytes = [0u8; MAX_WRITE];
    let [high, low] = code.to_be_bytes();
    bytes[0] = high;
    bytes[1] = low;
    let mut i = 0;
    while i < args.len() {
        let w = word(args[i]);
        bytes[2 + 3 * i] = w[0];
        bytes[3 + 3 * i] = w[1];
        bytes[4 + 3 * i] = w[2];
        i += 1;
    }
    let (bytes, _) = bytes.split_at(2 + 3 * args.len());
    Transaction::write(address, bytes)
}

/// The `N` words of a reply, each checked against its CRC.
pub(crate) fn words<const N: usize>(reply: &[u8]) -> Result<[u16; N], Fault> {
    if reply.len() != 3 * N {
        return Err(Fault::Length);
    }
    let mut out = [0; N];
    for (w, chunk) in out.iter_mut().zip(reply.chunks_exact(3)) {
        let &[high, low, check] = chunk else { return Err(Fault::Length) };
        if crc([high, low]) != check {
            return Err(Fault::Crc);
        }
        *w = u16::from_be_bytes([high, low]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crc_is_sensirions() {
        // The example in every Sensirion datasheet.
        assert_eq!(crc([0xBE, 0xEF]), 0x92);
        // The SGP41's default compensation, from its datasheet.
        assert_eq!(word(0x8000), [0x80, 0x00, 0xA2]);
        assert_eq!(word(0x6666), [0x66, 0x66, 0x93]);
    }

    #[test]
    fn replies_are_checked() {
        assert_eq!(words::<2>(&[0xBE, 0xEF, 0x92, 0x80, 0x00, 0xA2]), Ok([0xBEEF, 0x8000]));
        assert_eq!(words::<2>(&[0xBE, 0xEF, 0x92, 0x80, 0x00, 0xA3]), Err(Fault::Crc));
        assert_eq!(words::<2>(&[0xBE, 0xEF, 0x92]), Err(Fault::Length));
    }

    #[test]
    fn commands_carry_their_words() {
        assert_eq!(command(0x62, 0x21AC).bytes(), [0x21, 0xAC]);
        assert_eq!(
            command_with(0x59, 0x2619, &[0x8000, 0x6666]).bytes(),
            [0x26, 0x19, 0x80, 0x00, 0xA2, 0x66, 0x66, 0x93]
        );
    }
}
