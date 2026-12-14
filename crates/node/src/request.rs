//! What a write request names, as every device's register bank checks it
//! before it changes anything (§5.2, the crate docs of `heatbus-protocol`):
//! each register is in the block and writable, a 32-bit one is written
//! whole, high word first, and every value is one a write takes. A bank
//! stages what [`written`] yields, checks the values against each other,
//! and only then commits, so a request changes all it names or nothing.

use heatbus_protocol::Exception;
use heatbus_registers::enums::Command;
use heatbus_registers::{Block, Reg};

/// The registers `values`, written from `start`, name in `block`, each with
/// its raw bits; the first error ends them.
pub const fn written<'a>(block: &'a Block, start: u16, values: &'a [u16]) -> Written<'a> {
    Written { block, start, values, offset: 0, failed: false }
}

/// The registers of one write request, from [`written`].
#[derive(Clone, Debug)]
pub struct Written<'a> {
    block: &'a Block,
    start: u16,
    values: &'a [u16],
    offset: usize,
    failed: bool,
}

impl Iterator for Written<'_> {
    type Item = Result<(&'static Reg, u32), Exception>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let &first = self.values.get(self.offset)?;
        let next = self.register(first);
        self.failed = next.is_err();
        Some(next)
    }
}

impl Written<'_> {
    /// The register at the current offset, whose first word is `first`.
    fn register(&mut self, first: u16) -> Result<(&'static Reg, u32), Exception> {
        let addr = u16::try_from(self.offset).ok().and_then(|o| self.start.checked_add(o));
        let addr = addr.ok_or(Exception::IllegalDataAddress)?;
        let reg = self.block.at(addr).filter(|r| r.access.writable()).ok_or(Exception::IllegalDataAddress)?;
        // A 32-bit register is written whole, high word first.
        let bits = match (reg.words(), self.values.get(self.offset + 1)) {
            (1, _) => u32::from(first),
            (_, Some(&low)) if addr == reg.addr => (u32::from(first) << 16) | u32::from(low),
            _ => return Err(Exception::IllegalDataAddress),
        };
        self.offset += usize::from(reg.words());
        if !reg.accepts(bits) {
            return Err(Exception::IllegalDataValue);
        }
        Ok((reg, bits))
    }
}

/// The low word of `bits`: a one-word register's value.
pub const fn low(bits: u32) -> u16 {
    let [_, _, hi, lo] = bits.to_be_bytes();
    u16::from_be_bytes([hi, lo])
}

/// The command `raw` names, if the platform supports it (`cmd`, §5.2);
/// exception 03 otherwise.
pub fn command(raw: u16, supported: &[Command]) -> Result<Command, Exception> {
    Command::from_raw(raw).filter(|c| supported.contains(c)).ok_or(Exception::IllegalDataValue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_registers::room_unit as ru;

    fn all(start: u16, values: &[u16]) -> Result<Vec<(&'static str, u32)>, Exception> {
        written(&ru::BLOCK, start, values).map(|r| r.map(|(reg, bits)| (reg.name, bits))).collect()
    }

    #[test]
    fn each_register_comes_with_its_bits_and_the_first_error_ends_them() {
        assert_eq!(
            all(ru::OVERRIDE_PERMANENT.addr, &[1, 0x0102, 0x0304, 1]),
            Ok(vec![("override_permanent", 1), ("local_time", 0x0102_0304), ("language", 1)])
        );
        assert_eq!(all(ru::LOCAL_TIME.addr + 1, &[0]), Err(Exception::IllegalDataAddress), "half a register");
        assert_eq!(all(ru::LOCAL_TIME.addr, &[0]), Err(Exception::IllegalDataAddress), "cut off");
        assert_eq!(all(ru::OVERRIDE_PERMANENT.addr, &[2]), Err(Exception::IllegalDataValue), "out of range");
        assert_eq!(all(ru::TEMP_AIR.addr, &[0]), Err(Exception::IllegalDataAddress), "read only");
        assert_eq!(all(u16::MAX, &[0, 0]), Err(Exception::IllegalDataAddress), "past the end");
        assert_eq!(low(0x0102_0304), 0x0304);
        assert_eq!(command(Command::Reboot.raw(), &[Command::Reboot]), Ok(Command::Reboot));
        assert_eq!(command(Command::Bootloader.raw(), &[Command::Reboot]), Err(Exception::IllegalDataValue));
    }
}
