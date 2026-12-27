//! Text in registers: a zone's name ([`crate::name`]), the Wi-Fi network's
//! name and password, the NTP server's ([`crate::network`]).
//!
//! Up to `N` bytes of UTF-8, padded with 0 bytes, carried two to a
//! register, the earlier in the high byte. All 0 is no text. A text is
//! valid UTF-8 without control characters, and its first 0 byte ends it:
//! what follows is padding, all 0. `N` is even, so a text fills whole
//! registers.

/// Up to `N` bytes of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Text<const N: usize>([u8; N]);

impl<const N: usize> Text<N> {
    /// No text.
    pub const EMPTY: Text<N> = Text([0; N]);

    /// The text of `bytes`, padding included, if valid: `N` bytes, UTF-8
    /// without control characters up to its first 0 byte, and only 0 bytes
    /// after it.
    pub fn from_bytes(bytes: &[u8]) -> Option<Text<N>> {
        let bytes: [u8; N] = bytes.try_into().ok()?;
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(N);
        let (text, padding) = bytes.split_at(end);
        let text = core::str::from_utf8(text).ok()?;
        (padding.iter().all(|&b| b == 0) && !text.chars().any(char::is_control)).then_some(Text(bytes))
    }

    /// The text of `text`, if it fits and is valid.
    pub fn of(text: &str) -> Option<Text<N>> {
        let mut bytes = [0; N];
        bytes.get_mut(..text.len())?.copy_from_slice(text.as_bytes());
        (!text.contains('\0')).then_some(())?;
        Text::from_bytes(&bytes)
    }

    /// The text of `text`, printable ASCII that fits, for a constant: any
    /// other does not compile there.
    pub const fn ascii(text: &str) -> Text<N> {
        let (text, mut bytes) = (text.as_bytes(), [0; N]);
        assert!(text.len() <= N, "the text is too long");
        let mut i = 0;
        while i < text.len() {
            assert!(matches!(text[i], b' '..=b'~'), "the text is not printable ASCII");
            bytes[i] = text[i];
            i += 1;
        }
        Text(bytes)
    }

    /// The text, empty for none.
    pub fn as_str(&self) -> &str {
        let end = self.0.iter().position(|&b| b == 0).unwrap_or(N);
        // Valid by construction; an empty name otherwise.
        core::str::from_utf8(&self.0[..end]).unwrap_or_default()
    }

    /// Whether it is empty.
    pub const fn is_empty(&self) -> bool {
        N == 0 || self.0[0] == 0
    }

    /// Its bytes, padding included: what is stored.
    pub const fn bytes(&self) -> &[u8; N] {
        &self.0
    }

    /// Its register `i`, 0 past the last.
    pub fn word(&self, i: usize) -> u16 {
        match self.0.get(2 * i..2 * i + 2) {
            Some(&[hi, lo]) => u16::from_be_bytes([hi, lo]),
            _ => 0,
        }
    }

    /// The text with `values` written from its register `first`, if they
    /// lie within it and the text they leave is valid.
    pub fn written(&self, first: usize, values: &[u16]) -> Option<Text<N>> {
        let mut bytes = self.0;
        let span = bytes.get_mut(2 * first..2 * (first + values.len()))?;
        for (pair, value) in span.chunks_exact_mut(2).zip(values) {
            pair.copy_from_slice(&value.to_be_bytes());
        }
        Text::from_bytes(&bytes)
    }
}
