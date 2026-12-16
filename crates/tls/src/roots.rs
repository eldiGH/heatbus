//! The roots a broker's certificate must lead to (a proposal, 16.12.2026):
//! Let's Encrypt's ECDSA root, ISRG Root X2, whose chains need only the
//! curves in [`crate::ecdsa`]. Its newer root, Root YE, is cross-signed by
//! X2, so its chains lead here too. The owner may add a root of their own
//! (a CA on the LAN), which [`check_root`] says whether the client can use.

/// ISRG Root X2, as DER: self-signed, P-384, valid until 17.09.2040.
/// SHA-256 fingerprint `69729b8e…1470`, as Let's Encrypt publishes it; taken
/// from the Mozilla trust store.
pub const ISRG_ROOT_X2: &[u8] = include_bytes!("isrg-root-x2.der");

/// Every root trusted.
pub const ALL: &[&[u8]] = &[ISRG_ROOT_X2];

/// The DER of an EC public key's algorithm identifier, id-ecPublicKey
/// (RFC 5480: 1.2.840.10045.2.1).
const EC_PUBLIC_KEY: &[u8] = &[0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];

/// Whether `der` can be a root the client trusts: a certificate (else
/// [`Rejected::Malformed`]) with an EC key, as the chains it signs are
/// checked only with ECDSA (else [`Rejected::UnsupportedScheme`]; RSA's
/// arithmetic needs a heap).
pub fn check_root(der: &[u8]) -> Result<(), Rejected> {
    let cert = pki_types::CertificateDer::from(der);
    let anchor = webpki::anchor_from_trusted_cert(&cert).map_err(|_| Rejected::Malformed)?;
    let key = anchor.subject_public_key_info.as_ref();
    if key.windows(EC_PUBLIC_KEY.len()).any(|w| w == EC_PUBLIC_KEY) { Ok(()) } else { Err(Rejected::UnsupportedScheme) }
}

use crate::verify::Rejected;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_of_ones_own_is_checked_before_it_is_trusted() {
        assert_eq!(check_root(ISRG_ROOT_X2), Ok(()));
        assert_eq!(check_root(include_bytes!("../tests/data/root.der")), Ok(()));
        assert_eq!(check_root(b"not a certificate"), Err(Rejected::Malformed));
        // ISRG Root X1, an RSA root: a certificate, but no chain under it can
        // be checked.
        assert_eq!(check_root(include_bytes!("../tests/data/rsa-root.der")), Err(Rejected::UnsupportedScheme));
    }

    #[test]
    fn each_root_is_a_trust_anchor() {
        for der in ALL {
            let der = pki_types::CertificateDer::from(*der);
            assert!(webpki::anchor_from_trusted_cert(&der).is_ok());
        }
    }
}
