//! A release's signature checked (§12.7; a proposal, 20.12.2026): ECDSA
//! P-256 with SHA-256 over the message `heatbus_node::update::signature`
//! lays out, by the release key compiled into the firmware.
//!
//! It lives here, beside the TLS code's ECDSA, so that only the
//! coordinator, which runs it as the root, links P-256: a room unit takes
//! its coordinator's image unsigned. No heap.

use core::fmt;

use p256::EncodedPoint;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};

/// A public key's bytes, as SEC1 encodes an uncompressed point: 0x04, then
/// `x` and `y`.
pub const KEY_LEN: usize = 65;
/// A signature's bytes: `r` then `s`, 32 each, big-endian.
pub const SIGNATURE_LEN: usize = 64;

/// Why a signature was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    /// The key is no point on the curve: a broken build, not the image's
    /// fault.
    Key,
    /// The signature is not one at all: `r` or `s` 0, or not below the
    /// curve's order (all zeros, as nothing written).
    Malformed,
    /// A signature, but not the key's of this message.
    Mismatch,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Key => "the release key is not a P-256 point",
            Error::Malformed => "no signature: r or s is zero or out of range",
            Error::Mismatch => "the signature is not the release key's of this image",
        })
    }
}

impl core::error::Error for Error {}

/// Whether `signature` is `key`'s of `message`. One ECDSA verification:
/// 86–89 ms on the RP2350 at 150 MHz (bench, 20.12.2026), a bad signature
/// as long as a good one; one with `r` or `s` out of range at once.
pub fn verify(key: &[u8; KEY_LEN], message: &[u8], signature: &[u8; SIGNATURE_LEN]) -> Result<(), Error> {
    let point = EncodedPoint::from_bytes(key).map_err(|_| Error::Key)?;
    let key = VerifyingKey::from_encoded_point(&point).map_err(|_| Error::Key)?;
    let signature = Signature::from_slice(signature).map_err(|_| Error::Malformed)?;
    key.verify(message, &signature).map_err(|_| Error::Mismatch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer;

    fn signer(seed: u8) -> SigningKey {
        SigningKey::from_slice(&[seed; 32]).unwrap()
    }

    fn public(key: &SigningKey) -> [u8; KEY_LEN] {
        key.verifying_key().to_encoded_point(false).as_bytes().try_into().unwrap()
    }

    fn sign(key: &SigningKey, message: &[u8]) -> [u8; SIGNATURE_LEN] {
        let signature: Signature = key.sign(message);
        signature.to_bytes().into()
    }

    #[test]
    fn the_keys_signature_of_the_message_is_taken_and_nothing_else() {
        let key = signer(7);
        let signature = sign(&key, b"a release");
        assert_eq!(verify(&public(&key), b"a release", &signature), Ok(()));
        assert_eq!(verify(&public(&key), b"a releasf", &signature), Err(Error::Mismatch));
        assert_eq!(verify(&public(&signer(9)), b"a release", &signature), Err(Error::Mismatch));
        let mut flipped = signature;
        flipped[10] ^= 1;
        assert_eq!(verify(&public(&key), b"a release", &flipped), Err(Error::Mismatch));
    }

    #[test]
    fn nothing_written_is_no_signature() {
        let key = public(&signer(7));
        assert_eq!(verify(&key, b"a release", &[0; SIGNATURE_LEN]), Err(Error::Malformed));
        assert_eq!(verify(&key, b"a release", &[0xFF; SIGNATURE_LEN]), Err(Error::Malformed));
    }

    #[test]
    fn a_key_off_the_curve_is_the_keys_fault() {
        let mut key = public(&signer(7));
        key[64] ^= 1;
        assert_eq!(verify(&key, b"a release", &[1; SIGNATURE_LEN]), Err(Error::Key));
    }
}
