//! Path addressing (§4.3): the sequence of port numbers from the asking node
//! to a device is its address.
//!
//! Encoding: 4 bits per hop, **first hop in the least significant nibble**,
//! a 0 nibble terminates. Ports are 1–15, up to 8 hops in 32 bits, carried in
//! two registers high word first. `[3,1,5]` is `0x0000_0513`: the low
//! nibble is the next hop, and a parent strips its own hop with `>> 4`
//! before passing the path down (§4.5).

use core::fmt;
use core::str::FromStr;

/// The most hops a path holds: 8 nibbles of 32 bits.
pub const MAX_HOPS: usize = 8;
/// The highest port number; 0 ends a path.
pub const MAX_PORT: u8 = 15;

/// Why a path is not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PathError {
    /// A port outside 1–15.
    Port(u8),
    /// More than 8 hops.
    TooLong,
    /// A nonzero nibble after the terminator, or text that is not a list of
    /// ports.
    Malformed,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::Port(port) => write!(f, "port {port} is outside 1–{MAX_PORT}"),
            PathError::TooLong => write!(f, "more than {MAX_HOPS} hops"),
            PathError::Malformed => f.write_str("malformed path"),
        }
    }
}

impl core::error::Error for PathError {}

/// A device's address: the ports from the asking node to it, valid by
/// construction.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Path(u32);

impl Path {
    /// `[]`: the node being asked.
    pub const HERE: Path = Path(0);

    /// The path a raw 32-bit value encodes.
    pub const fn from_raw(raw: u32) -> Result<Path, PathError> {
        // Valid iff the nonzero nibbles form a contiguous run from the bottom.
        let mut rest = raw;
        while rest & 0xF != 0 {
            rest >>= 4;
        }
        if rest == 0 { Ok(Path(raw)) } else { Err(PathError::Malformed) }
    }

    /// The path encoded in 32 bits.
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// The path through `hops`, first hop first.
    pub fn from_hops(hops: &[u8]) -> Result<Path, PathError> {
        if hops.len() > MAX_HOPS {
            return Err(PathError::TooLong);
        }
        let mut raw = 0u32;
        for (i, &port) in hops.iter().enumerate() {
            if port == 0 || port > MAX_PORT {
                return Err(PathError::Port(port));
            }
            raw |= u32::from(port) << (4 * i);
        }
        Ok(Path(raw))
    }

    /// Number of hops.
    pub const fn len(self) -> usize {
        (32 - self.0.leading_zeros() as usize).div_ceil(4)
    }

    /// Whether the path leads nowhere: the node being asked.
    pub const fn is_here(self) -> bool {
        self.0 == 0
    }

    /// No hops: the same as [`Path::is_here`].
    pub const fn is_empty(self) -> bool {
        self.is_here()
    }

    /// The port the next hop leaves through.
    pub const fn first(self) -> Option<u8> {
        match first_hop(self.0) {
            0 => None,
            port => Some(port),
        }
    }

    /// The path as seen from the next hop: the first hop stripped.
    #[must_use]
    pub const fn rest(self) -> Path {
        Path(self.0 >> 4)
    }

    /// The port of the coordinator at `above` that this path leads to, where
    /// it is one hop below it.
    pub fn port_on(self, above: Path) -> Option<u8> {
        let mut hops = self.hops();
        let through = above.hops().all(|hop| hops.next() == Some(hop));
        let port = hops.next().filter(|_| through)?;
        hops.next().is_none().then_some(port)
    }

    /// The path as seen from the parent that reaches this node through `port`.
    pub const fn prepend(self, port: u8) -> Result<Path, PathError> {
        if port == 0 || port > MAX_PORT {
            return Err(PathError::Port(port));
        }
        if self.len() == MAX_HOPS {
            return Err(PathError::TooLong);
        }
        Ok(Path((self.0 << 4) | port as u32))
    }

    /// The ports, first hop first.
    pub fn hops(self) -> impl Iterator<Item = u8> {
        let mut rest = self.0;
        core::iter::from_fn(move || {
            let port = first_hop(rest);
            rest >>= 4;
            (port != 0).then_some(port)
        })
    }

    /// The two selector registers, high word first.
    pub const fn to_words(self) -> [u16; 2] {
        let [a, b, c, d] = self.0.to_be_bytes();
        [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]
    }

    /// The path in two selector registers, high word first.
    pub const fn from_words(words: [u16; 2]) -> Result<Path, PathError> {
        Path::from_raw(((words[0] as u32) << 16) | words[1] as u32)
    }
}

/// `[3,1,5]`, `[]` for the node itself.
impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        for (i, port) in self.hops().enumerate() {
            if i > 0 {
                f.write_str(",")?;
            }
            write!(f, "{port}")?;
        }
        f.write_str("]")
    }
}

impl fmt::Debug for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Path{self} ({:#010x})", self.0)
    }
}

/// Parses `[3,1,5]`, `3,1,5`, `3.1.5` or `3/1/5`; `[]` or empty is [`Path::HERE`].
impl FromStr for Path {
    type Err = PathError;

    fn from_str(s: &str) -> Result<Path, PathError> {
        let s = s.trim();
        let s = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(s).trim();
        if s.is_empty() {
            return Ok(Path::HERE);
        }
        let mut hops = [0u8; MAX_HOPS];
        let mut n = 0;
        for part in s.split([',', '.', '/']) {
            let port: u8 = part.trim().parse().map_err(|_| PathError::Malformed)?;
            *hops.get_mut(n).ok_or(PathError::TooLong)? = port;
            n += 1;
        }
        Path::from_hops(&hops[..n])
    }
}

/// The lowest nibble of a raw path: its first hop, 0 at the end.
const fn first_hop(raw: u32) -> u8 {
    raw.to_le_bytes()[0] & 0xF
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_hop_is_the_low_nibble() {
        let p = Path::from_hops(&[3, 1, 5]).unwrap();
        assert_eq!(p.raw(), 0x0000_0513);
        assert_eq!(p.first(), Some(3));
        assert_eq!(p.len(), 3);
        assert_eq!(Path::from_hops(&[1, 1, 1]).unwrap().raw(), 0x111);
    }

    #[test]
    fn a_port_is_told_of_the_coordinator_right_above() {
        let path = |hops: &[u8]| Path::from_hops(hops).unwrap();
        assert_eq!(path(&[3]).port_on(Path::HERE), Some(3));
        assert_eq!(path(&[1, 1, 5]).port_on(path(&[1, 1])), Some(5));
        for (of, above) in
            [(&[1, 1, 5][..], &[1][..]), (&[1, 1, 5], &[1, 2]), (&[1], &[1]), (&[1], &[1, 1]), (&[], &[])]
        {
            assert_eq!(path(of).port_on(path(above)), None, "{of:?} on {above:?}");
        }
    }

    #[test]
    fn stripping_and_prepending_follow_the_chain() {
        // K1 -port1-> K2 -port1-> K3 -port1-> room unit (§4.5)
        let from_k1 = Path::from_hops(&[1, 1, 1]).unwrap();
        let from_k2 = from_k1.rest();
        assert_eq!(from_k2, Path::from_hops(&[1, 1]).unwrap());
        assert_eq!(from_k2.rest().rest(), Path::from_hops(&[1]).unwrap().rest());
        assert!(from_k1.rest().rest().rest().is_here());
        assert_eq!(from_k2.prepend(1), Ok(from_k1));
        // K1 learns of K2's child [4] through its own port 2.
        assert_eq!(Path::from_hops(&[4]).unwrap().prepend(2).unwrap().to_string(), "[2,4]");
    }

    #[test]
    fn limits() {
        let eight = Path::from_hops(&[15; 8]).unwrap();
        assert_eq!(eight.raw(), 0xFFFF_FFFF);
        assert_eq!(eight.len(), 8);
        assert_eq!(eight.prepend(1), Err(PathError::TooLong));
        assert_eq!(Path::from_hops(&[1; 9]), Err(PathError::TooLong));
        assert_eq!(Path::from_hops(&[16]), Err(PathError::Port(16)));
        assert_eq!(Path::from_hops(&[2, 0, 3]), Err(PathError::Port(0)));
    }

    #[test]
    fn raw_values_with_holes_are_rejected() {
        assert_eq!(Path::from_raw(0x0000_0105), Err(PathError::Malformed));
        assert_eq!(Path::from_raw(0x1000_0000), Err(PathError::Malformed));
        assert!(Path::from_raw(0).unwrap().is_here());
    }

    #[test]
    fn words_are_high_first() {
        let p = Path::from_hops(&[1, 2, 3, 4, 5]).unwrap();
        assert_eq!(p.to_words(), [0x0005, 0x4321]);
        assert_eq!(Path::from_words(p.to_words()), Ok(p));
    }

    #[test]
    fn text_round_trip() {
        for s in ["[]", "[3]", "[3,1,5]", "[15,15,15,15,15,15,15,15]"] {
            assert_eq!(s.parse::<Path>().unwrap().to_string(), s);
        }
        assert_eq!("3.1.5".parse::<Path>(), Path::from_hops(&[3, 1, 5]));
        assert_eq!("x".parse::<Path>(), Err(PathError::Malformed));
        assert_eq!("1,2,3,4,5,6,7,8,9".parse::<Path>(), Err(PathError::TooLong));
    }
}
