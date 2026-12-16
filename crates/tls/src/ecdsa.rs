//! The signatures `rustls-webpki` may check, from RustCrypto's curves:
//! ECDSA on P-256 with SHA-256 and on P-384 with SHA-384, the pairs
//! Let's Encrypt's ECDSA chains and TLS 1.3 use. A key on one curve with
//! the other's hash is not taken, nor RSA (its RustCrypto crate needs a
//! heap).

use p256::ecdsa::signature::Verifier as _;
use pki_types::{AlgorithmIdentifier, InvalidSignature, SignatureVerificationAlgorithm, alg_id};

/// ECDSA on P-256 with SHA-256.
#[derive(Debug)]
pub struct P256Sha256;

/// ECDSA on P-384 with SHA-384.
#[derive(Debug)]
pub struct P384Sha384;

impl SignatureVerificationAlgorithm for P256Sha256 {
    fn verify_signature(&self, public_key: &[u8], message: &[u8], signature: &[u8]) -> Result<(), InvalidSignature> {
        let key = p256::ecdsa::VerifyingKey::from_sec1_bytes(public_key).map_err(|_| InvalidSignature)?;
        let signature = p256::ecdsa::Signature::from_der(signature).map_err(|_| InvalidSignature)?;
        key.verify(message, &signature).map_err(|_| InvalidSignature)
    }

    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_P256
    }

    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_SHA256
    }
}

impl SignatureVerificationAlgorithm for P384Sha384 {
    fn verify_signature(&self, public_key: &[u8], message: &[u8], signature: &[u8]) -> Result<(), InvalidSignature> {
        let key = p384::ecdsa::VerifyingKey::from_sec1_bytes(public_key).map_err(|_| InvalidSignature)?;
        let signature = p384::ecdsa::Signature::from_der(signature).map_err(|_| InvalidSignature)?;
        key.verify(message, &signature).map_err(|_| InvalidSignature)
    }

    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_P384
    }

    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_SHA384
    }
}

/// Every signature taken.
pub static ALL: &[&dyn SignatureVerificationAlgorithm] = &[&P256Sha256, &P384Sha384];
