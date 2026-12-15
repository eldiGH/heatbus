//! A firmware image as the RP2350's boot ROM reads it: its `IMAGE_DEF`
//! block (RP2350 datasheet §5.9), which must lie in the first 4 KiB, and
//! in it the image type item, whose try-before-you-buy flag makes the boot
//! ROM run a newly installed image on trial (§5.1.17).
//!
//! An image sent down the tree carries that flag, so that a board that
//! boots it returns to its old image unless the new one confirms itself.
//! An image flashed by hand at the flash's start must not: the boot ROM
//! will not boot an image so flagged except as a flash update. The flag is
//! therefore set on the image as it is sent ([`try_before_you_buy`]), not
//! at build time.

use core::fmt;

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

/// The image type's flags.
fn flags(image: &[u8], at: usize) -> u16 {
    let [_, _, low, high] = word(image, at).expect("the item lies in the image").to_le_bytes();
    u16::from_le_bytes([low, high])
}

/// Flag `image` for try before you buy, if it is an RP2350 executable.
pub fn try_before_you_buy(image: &mut [u8]) -> Result<(), ImageError> {
    let at = image_type(image)?;
    let flags = self::flags(image, at);
    if flags & KIND_MASK != KIND_EXE || flags & CHIP_MASK != CHIP_RP2350 {
        return Err(ImageError::NotExecutable);
    }
    image[at + 2..at + 4].copy_from_slice(&(flags | TBYB).to_le_bytes());
    Ok(())
}

/// Whether `image` is flagged for try before you buy.
pub fn is_try_before_you_buy(image: &[u8]) -> Result<bool, ImageError> {
    let at = image_type(image)?;
    Ok(flags(image, at) & TBYB != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn the_flag_is_set_in_the_image_type_and_nowhere_else() {
        let mut img = image();
        assert_eq!(is_try_before_you_buy(&img), Ok(false));
        let before = img.clone();
        try_before_you_buy(&mut img).unwrap();
        assert_eq!(is_try_before_you_buy(&img), Ok(true));
        let changed: Vec<usize> = (0..img.len()).filter(|&i| img[i] != before[i]).collect();
        assert_eq!(changed, [0x117], "the image type's high byte");
        assert_eq!(img[0x117], 0x90);
    }

    #[test]
    fn an_image_without_an_executable_image_def_is_refused() {
        assert_eq!(try_before_you_buy(&mut [0; 64]), Err(ImageError::NoImageDef));
        let mut elf = image();
        elf[..4].copy_from_slice(b"\x7fELF");
        elf.drain(..0x200);
        assert_eq!(try_before_you_buy(&mut elf), Err(ImageError::NoImageDef));
        let mut data = image();
        data[0x116] = 0x02;
        assert_eq!(try_before_you_buy(&mut data), Err(ImageError::NotExecutable));
    }
}
