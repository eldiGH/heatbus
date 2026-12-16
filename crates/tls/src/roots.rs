//! The roots a broker's certificate must lead to (a proposal, 16.12.2026):
//! Let's Encrypt's ECDSA root, ISRG Root X2, whose chains need only the
//! curves in [`crate::ecdsa`]. Its newer root, Root YE, is cross-signed by
//! X2, so its chains lead here too. A CA of one's own, or another public
//! one, is not trusted yet.

/// ISRG Root X2, as DER: self-signed, P-384, valid until 17.09.2040.
/// SHA-256 fingerprint `69729b8e…1470`, as Let's Encrypt publishes it; taken
/// from the Mozilla trust store.
pub const ISRG_ROOT_X2: &[u8] = include_bytes!("isrg-root-x2.der");

/// Every root trusted.
pub const ALL: &[&[u8]] = &[ISRG_ROOT_X2];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_root_is_a_trust_anchor() {
        for der in ALL {
            let der = pki_types::CertificateDer::from(*der);
            assert!(webpki::anchor_from_trusted_cert(&der).is_ok());
        }
    }
}
