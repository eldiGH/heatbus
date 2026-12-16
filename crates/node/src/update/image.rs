//! A firmware image as the RP2350's boot ROM reads it: its `IMAGE_DEF`
//! block (RP2350 datasheet §5.9), which must lie in the first 4 KiB, and
//! in it the image type item, whose try-before-you-buy flag makes the boot
//! ROM run a newly installed image on trial (§5.1.17).
//!
//! An image sent down the tree carries that flag, so that a board that
//! boots it returns to its old image unless the new one confirms itself.
//! An image flashed by hand at the flash's start must not: the boot ROM
//! will not boot an image so flagged except as a flash update. The flag is
//! therefore set on the image as it is sent ([`Image`]), not at build time:
//! a coordinator sends its own running image to a child coordinator
//! straight from its flash, which it cannot change, and which the boot ROM
//! rewrote without the flag when the image was confirmed.

use core::fmt;

use sha2::{Digest, Sha256};

/// Where the boot ROM looks for the first block.
const SEARCH: usize = 4096;
/// A block's first word.
const MARKER_START: u32 = 0xFFFF_DED3;
/// The image type item (`PICOBIN_BLOCK_ITEM_1BS_IMAGE_TYPE`).
const ITEM_IMAGE_TYPE: u8 = 0x42;
/// The last item of a block, which closes it (`PICOBIN_BLOCK_ITEM_2BS_LAST`).
const ITEM_LAST: u8 = 0x7F;
/// An item whose size takes two bytes rather than one.
const SIZE_FLAG: u8 = 0x80;
/// The image type's kind: an executable.
const KIND_MASK: u16 = 0x000F;
const KIND_EXE: u16 = 0x0001;
/// The image type's chip: the RP2350.
const CHIP_MASK: u16 = 0x7000;
const CHIP_RP2350: u16 = 0x1000;
/// The image type's try-before-you-buy flag.
const TBYB: u16 = 0x8000;

/// Why an image cannot be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ImageError {
    /// No block with an image type in its first 4 KiB: not an RP2350 image,
    /// or not a binary (an ELF file, say).
    NoImageDef,
    /// The image type is not an RP2350 executable.
    NotExecutable,
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ImageError::NoImageDef => "no IMAGE_DEF in the first 4 KiB: not an RP2350 binary image",
            ImageError::NotExecutable => "the IMAGE_DEF is not an RP2350 executable",
        })
    }
}

impl core::error::Error for ImageError {}

/// The word at `at`, little-endian, if the image holds it.
fn word(image: &[u8], at: usize) -> Option<u32> {
    let bytes = image.get(at..at + 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// Where the image type item lies: the byte offset of its word.
fn image_type(image: &[u8]) -> Result<usize, ImageError> {
    let end = image.len().min(SEARCH);
    for start in (0..end).step_by(4).filter(|&at| word(image, at) == Some(MARKER_START)) {
        let mut at = start + 4;
        while let Some(item) = word(image, at) {
            let [kind, low, high, _] = item.to_le_bytes();
            let words =
                if kind & SIZE_FLAG == 0 { usize::from(low) } else { usize::from(u16::from_le_bytes([low, high])) };
            match kind & !SIZE_FLAG {
                ITEM_LAST => break,
                _ if kind == ITEM_IMAGE_TYPE => return Ok(at),
                _ if words == 0 => break,
                _ => at += 4 * words,
            }
        }
    }
    Err(ImageError::NoImageDef)
}

/// Where the image type's flags lie in `head`, the image's first bytes,
/// and the flags as sent, with try before you buy; if it is an RP2350
/// executable.
fn executable(head: &[u8]) -> Result<(usize, [u8; 2]), ImageError> {
    let at = image_type(head)?;
    let flags = self::flags(head, at);
    if flags & KIND_MASK != KIND_EXE || flags & CHIP_MASK != CHIP_RP2350 {
        return Err(ImageError::NotExecutable);
    }
    Ok((at + 2, (flags | TBYB).to_le_bytes()))
}

/// The image type's flags.
fn flags(image: &[u8], at: usize) -> u16 {
    let [_, _, low, high] = word(image, at).expect("the item lies in the image").to_le_bytes();
    u16::from_le_bytes([low, high])
}

/// Where an image's bytes are read from.
#[derive(Clone, Copy, Debug)]
enum Bytes<'a> {
    /// Bytes that stay as they are while the image is sent: a file, or the
    /// firmware's own image in its flash.
    Slice(&'a [u8]),
    /// Bytes that may change under the sender (a partition the parent may
    /// begin to write again), each read by `read`; `len` of them.
    Read { len: usize, read: fn(usize) -> u8 },
}

impl Bytes<'_> {
    const fn len(&self) -> usize {
        match self {
            Bytes::Slice(bytes) => bytes.len(),
            Bytes::Read { len, .. } => *len,
        }
    }

    /// Byte `i`; `None` past the end.
    fn get(&self, i: usize) -> Option<u8> {
        match self {
            Bytes::Slice(bytes) => bytes.get(i).copied(),
            Bytes::Read { len, read } => (i < *len).then(|| read(i)),
        }
    }
}

/// An image as it is sent: the bytes of a binary from the flash's start
/// (as `rust-objcopy -O binary` makes from the firmware's ELF, or as the
/// firmware finds itself in its flash), flagged for try before you buy and
/// padded with 0xFF to an even length as they are read, and their SHA-256
/// so read. The bytes themselves are not changed.
#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    bytes: Bytes<'a>,
    /// Where the image type's flags lie.
    flags_at: usize,
    /// The flags, with try before you buy.
    flags: [u8; 2],
    sha256: [u8; 32],
}

impl<'a> Image<'a> {
    /// The image of `bytes`, if they are an RP2350 executable. Hashes
    /// them: about 60 ms for 260 KB on the RP2350 at 150 MHz.
    pub fn new(bytes: &'a [u8]) -> Result<Image<'a>, ImageError> {
        let (flags_at, flags) = executable(bytes)?;
        let mut image = Image { bytes: Bytes::Slice(bytes), flags_at, flags, sha256: [0; 32] };
        let mut hasher = Sha256::new();
        hasher.update(&bytes[..image.flags_at]);
        hasher.update(image.flags);
        hasher.update(&bytes[image.flags_at + 2..]);
        if bytes.len() % 2 == 1 {
            hasher.update([0xFF]);
        }
        image.sha256 = hasher.finalize().into();
        Ok(image)
    }

    /// The image a coordinator received and holds, to pass on before it
    /// boots it (§12.7): `len` bytes as they were sent to it, flagged and
    /// padded already, each read by `read` (the partition may be written
    /// again while it is sent, which the receiving device's hash check then
    /// catches), whose SHA-256 the transfer checked as it arrived, `sha256`.
    /// Not hashed again: that would hold the processor for most of a
    /// second, reading the flash uncached.
    pub fn received(len: usize, read: fn(usize) -> u8, sha256: [u8; 32]) -> Result<Image<'static>, ImageError> {
        let mut head = [0xFF; SEARCH];
        for (i, byte) in head.iter_mut().enumerate().take(len) {
            *byte = read(i);
        }
        let (flags_at, flags) = executable(&head[..len.min(SEARCH)])?;
        Ok(Image { bytes: Bytes::Read { len, read }, flags_at, flags, sha256 })
    }

    /// Its length as sent: even.
    pub const fn len(&self) -> usize {
        self.bytes.len().next_multiple_of(2)
    }

    /// Whether it is empty, which an executable never is.
    pub const fn is_empty(&self) -> bool {
        self.bytes.len() == 0
    }

    /// Its SHA-256 as sent.
    pub const fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// Byte `i` as sent: 0xFF past the end.
    pub fn byte(&self, i: usize) -> u8 {
        match i.checked_sub(self.flags_at) {
            Some(j @ 0..=1) => self.flags[j],
            _ => self.bytes.get(i).unwrap_or(0xFF),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `image` is flagged for try before you buy.
    fn is_try_before_you_buy(image: &[u8]) -> Result<bool, ImageError> {
        let at = image_type(image)?;
        Ok(flags(image, at) & TBYB != 0)
    }

    /// An image as embassy-rp lays it out: a vector table, then the
    /// `IMAGE_DEF` block (marker, image type, last, link, end marker).
    fn image() -> Vec<u8> {
        let mut image = vec![0u8; 0x200];
        let block: [u32; 5] = [MARKER_START, 0x1021_0142, 0x0000_01FF, 0, 0xAB12_3579];
        for (i, w) in block.iter().enumerate() {
            image[0x110 + 4 * i..0x114 + 4 * i].copy_from_slice(&w.to_le_bytes());
        }
        image
    }

    /// The image as sent, byte by byte.
    fn sent(image: &Image<'_>) -> Vec<u8> {
        (0..image.len()).map(|i| image.byte(i)).collect()
    }

    #[test]
    fn the_flag_is_set_in_the_image_type_and_nowhere_else_and_the_hash_is_of_what_is_sent() {
        static HELD: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let bytes = image();
        assert_eq!(is_try_before_you_buy(&bytes), Ok(false));
        let img = Image::new(&bytes).unwrap();
        let sent = sent(&img);
        assert_eq!(is_try_before_you_buy(&sent), Ok(true));
        let changed: Vec<usize> = (0..sent.len()).filter(|&i| sent[i] != bytes[i]).collect();
        assert_eq!(changed, [0x117], "the image type's high byte");
        assert_eq!(sent[0x117], 0x90);
        assert_eq!(img.sha256(), <[u8; 32]>::from(Sha256::digest(&sent)));
        assert_eq!(Image::new(&sent).unwrap().sha256(), img.sha256(), "one flagged already is sent the same");
        // A coordinator holding the image passes it on as it came.
        HELD.set(sent.clone()).unwrap();
        let held = Image::received(sent.len(), |i| HELD.get().unwrap()[i], img.sha256()).unwrap();
        assert_eq!((self::sent(&held), held.sha256()), (sent, img.sha256()));
    }

    #[test]
    fn an_odd_image_is_padded_with_0xff() {
        let mut bytes = image();
        bytes.push(0x42);
        let img = Image::new(&bytes).unwrap();
        assert_eq!((img.len(), img.byte(0x200), img.byte(0x201)), (0x202, 0x42, 0xFF));
        assert_eq!(img.sha256(), <[u8; 32]>::from(Sha256::digest(sent(&img))));
    }

    #[test]
    fn an_image_without_an_executable_image_def_is_refused() {
        assert_eq!(Image::new(&[0; 64]).err(), Some(ImageError::NoImageDef));
        let mut elf = image();
        elf[..4].copy_from_slice(b"\x7fELF");
        elf.drain(..0x200);
        assert_eq!(Image::new(&elf).err(), Some(ImageError::NoImageDef));
        let mut data = image();
        data[0x116] = 0x02;
        assert_eq!(Image::new(&data).err(), Some(ImageError::NotExecutable));
    }
}
