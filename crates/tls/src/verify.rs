//! Checking the server in a TLS 1.3 handshake (RFC 8446 §4.4): its
//! certificate chain against [`crate::roots`] for the host it was asked
//! for at the time given ([`check_chain`]), then its `CertificateVerify`,
//! the transcript signed with that certificate's key ([`check_signature`]).
//! [`Verifier`] does both for `embedded-tls`, [`Provider`] gives it to the
//! handshake with the random numbers.
//!
//! Whom it trusts is a [`Trust`]: certificates leading to given roots,
//! or, where the owner turns the check off (a broker on the LAN with a
//! certificate of its own, 16.12.2026), anyone, the connection then only
//! encrypted: a server on the network that pretends to be the broker is
//! not told apart.
//!
//! The handshake calls the verifier as the messages arrive; the
//! certificate's record may be gone by the signature's, so the verifier
//! keeps a copy of the leaf certificate ([`LEAF_BYTES`]) and the
//! transcript's hash in between.

use core::fmt;
use core::marker::PhantomData;
use core::time::Duration;

use digest::Digest;
use embedded_tls::{
    CertificateEntryRef, CertificateRef, CertificateVerifyRef, CryptoProvider, CryptoRngCore, SignatureScheme,
    TlsCipherSuite, TlsError, TlsVerifier,
};
use heapless::Vec;
use pki_types::{CertificateDer, ServerName, SignatureVerificationAlgorithm, TrustAnchor, UnixTime};
use webpki::{EndEntityCert, KeyUsage};

use crate::ecdsa;

/// The largest leaf certificate kept: Let's Encrypt's ECDSA ones are
/// about 1.3 KB.
pub const LEAF_BYTES: usize = 2048;
/// The longest host name checked: the broker's setting's.
pub const HOST_BYTES: usize = 64;
/// The most certificates a server may send, as `embedded-tls` takes them.
const CHAIN: usize = 16;
/// The most roots trusted at once.
pub const ROOTS: usize = 4;
/// The largest transcript hash: SHA-384's.
const HASH_BYTES: usize = 48;
/// What the server signs in `CertificateVerify` before the transcript's
/// hash (RFC 8446 §4.4.3): 64 spaces, this context and a 0 byte.
const CONTEXT: &[u8] = b"TLS 1.3, server CertificateVerify\x00";

/// Why a server was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Rejected {
    /// A certificate that could not be read, or no certificate.
    Malformed,
    /// A leaf certificate longer than [`LEAF_BYTES`].
    TooLarge,
    /// A certificate in the chain had expired.
    Expired,
    /// A certificate in the chain was not valid yet: or the clock is wrong.
    NotValidYet,
    /// The chain leads to no root trusted.
    UnknownIssuer,
    /// A signature in the chain does not hold, or uses an algorithm not
    /// taken ([`crate::ecdsa`]).
    BadSignature,
    /// The certificate is not for the host asked for.
    WrongName,
    /// The chain breaks another rule: an issuer that is no CA, a leaf not
    /// for servers, a constraint.
    Invalid,
    /// The server's `CertificateVerify` does not hold with its
    /// certificate's key: it does not hold the key.
    NotItsKey,
    /// The server signed with a scheme not taken.
    UnsupportedScheme,
    /// The handshake's messages out of turn: a signature before the
    /// certificate, or a second certificate.
    OutOfTurn,
}

impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Rejected::Malformed => "a certificate that cannot be read",
            Rejected::TooLarge => "a certificate too large to keep",
            Rejected::Expired => "a certificate that has expired",
            Rejected::NotValidYet => "a certificate not valid yet (or a wrong clock)",
            Rejected::UnknownIssuer => "a certificate that leads to no trusted root",
            Rejected::BadSignature => "a signature in the chain that does not hold, or is not ECDSA",
            Rejected::WrongName => "a certificate for another name",
            Rejected::Invalid => "a chain that breaks the rules",
            Rejected::NotItsKey => "a server that does not hold its certificate's key",
            Rejected::UnsupportedScheme => "a signature scheme the root does not take",
            Rejected::OutOfTurn => "a handshake out of turn",
        })
    }
}

impl core::error::Error for Rejected {}

impl From<webpki::Error> for Rejected {
    fn from(e: webpki::Error) -> Rejected {
        use webpki::Error as E;
        match e {
            E::CertExpired { .. } => Rejected::Expired,
            E::CertNotValidYet { .. } => Rejected::NotValidYet,
            E::UnknownIssuer => Rejected::UnknownIssuer,
            E::CertNotValidForName(_) => Rejected::WrongName,
            E::InvalidSignatureForPublicKey
            | E::SignatureAlgorithmMismatch
            | E::UnsupportedSignatureAlgorithmContext(_)
            | E::UnsupportedSignatureAlgorithmForPublicKeyContext(_) => Rejected::BadSignature,
            E::BadDer | E::BadDerTime | E::TrailingData(_) | E::UnsupportedCertVersion => Rejected::Malformed,
            _ => Rejected::Invalid,
        }
    }
}

/// Check `chain`, the server's certificates with its own first, for
/// `host` at `now_s` (Unix seconds): a path from it through the others to
/// one of `roots` (DER; [`crate::roots::ALL`], at most [`ROOTS`]; any
/// that is no certificate is left out), each certificate valid
/// then, each issuer a CA, the leaf for servers and for `host`.
pub fn check_chain(chain: &[&[u8]], host: &str, now_s: u64, roots: &[&[u8]]) -> Result<(), Rejected> {
    let (leaf, rest) = chain.split_first().ok_or(Rejected::Malformed)?;
    let leaf = CertificateDer::from(*leaf);
    let leaf = EndEntityCert::try_from(&leaf)?;
    let intermediates: Vec<CertificateDer<'_>, CHAIN> = rest.iter().map(|&der| CertificateDer::from(der)).collect();
    let roots: Vec<CertificateDer<'_>, ROOTS> = roots.iter().map(|&der| CertificateDer::from(der)).collect();
    // A root that is no certificate (an owner's file gone wrong) vouches
    // for nothing, and leaves the others trusted.
    let anchors: Vec<TrustAnchor<'_>, ROOTS> =
        roots.iter().filter_map(|root| webpki::anchor_from_trusted_cert(root).ok()).collect();
    let now = UnixTime::since_unix_epoch(Duration::from_secs(now_s));
    leaf.verify_for_usage(ecdsa::ALL, &anchors, &intermediates, now, KeyUsage::server_auth(), None, None)?;
    let name = ServerName::try_from(host).map_err(|_| Rejected::WrongName)?;
    leaf.verify_is_valid_for_subject_name(&name)?;
    Ok(())
}

/// Check the server's `CertificateVerify`: `signature`, by `scheme`, over
/// `transcript` (the handshake's hash up to its certificate) with `leaf`'s
/// key.
pub fn check_signature(
    leaf: &[u8],
    scheme: SignatureScheme,
    transcript: &[u8],
    signature: &[u8],
) -> Result<(), Rejected> {
    let algorithm: &dyn SignatureVerificationAlgorithm = match scheme {
        SignatureScheme::EcdsaSecp256r1Sha256 => &ecdsa::P256Sha256,
        SignatureScheme::EcdsaSecp384r1Sha384 => &ecdsa::P384Sha384,
        _ => return Err(Rejected::UnsupportedScheme),
    };
    let mut signed: Vec<u8, { 64 + CONTEXT.len() + HASH_BYTES }> = Vec::new();
    signed.resize(64, b' ').map_err(|_| Rejected::Malformed)?;
    signed.extend_from_slice(CONTEXT).map_err(|_| Rejected::Malformed)?;
    signed.extend_from_slice(transcript).map_err(|_| Rejected::Malformed)?;
    let leaf = CertificateDer::from(leaf);
    let leaf = EndEntityCert::try_from(&leaf)?;
    leaf.verify_signature(algorithm, &signed, signature).map_err(|_| Rejected::NotItsKey)
}

/// Whom a [`Verifier`] takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust<'r> {
    /// A server whose chain leads to one of these roots (DER), for the
    /// host asked for.
    Roots(&'r [&'r [u8]]),
    /// Any server that holds the key of the certificate it sends, whoever
    /// issued it and for whatever name: the connection is encrypted, but
    /// whom it is with is not checked.
    Anyone,
}

/// The server's checker for `embedded-tls`, for one handshake.
pub struct Verifier<'r, CipherSuite> {
    trust: Trust<'r>,
    host: heapless::String<HOST_BYTES>,
    now_s: u64,
    leaf: Option<Vec<u8, LEAF_BYTES>>,
    transcript: Vec<u8, HASH_BYTES>,
    verified: bool,
    rejected: Option<Rejected>,
    suite: PhantomData<CipherSuite>,
}

impl<'r, CipherSuite> Verifier<'r, CipherSuite> {
    /// A checker of a server for `host` at `now_s` (Unix seconds), taking
    /// whom `trust` says; `None` for a host longer than [`HOST_BYTES`].
    pub fn new(host: &str, now_s: u64, trust: Trust<'r>) -> Option<Self> {
        Some(Verifier {
            trust,
            host: heapless::String::try_from(host).ok()?,
            now_s,
            leaf: None,
            transcript: Vec::new(),
            verified: false,
            rejected: None,
            suite: PhantomData,
        })
    }

    /// Whether the server's chain and its `CertificateVerify` both held.
    pub const fn verified(&self) -> bool {
        self.verified
    }

    /// Why the server was not taken, if it was not.
    pub const fn rejected(&self) -> Option<Rejected> {
        self.rejected
    }

    /// `result`, remembered where it failed, as `embedded-tls` takes it.
    fn note(&mut self, result: Result<(), Rejected>, error: TlsError) -> Result<(), TlsError> {
        result.map_err(|why| {
            self.rejected = Some(why);
            error
        })
    }
}

impl<CipherSuite: TlsCipherSuite> TlsVerifier<CipherSuite> for Verifier<'_, CipherSuite> {
    /// The name `embedded-tls` sends in the handshake must be the one
    /// checked.
    fn set_hostname_verification(&mut self, hostname: &str) -> Result<(), TlsError> {
        if hostname == self.host.as_str() { Ok(()) } else { Err(TlsError::InvalidCertificate) }
    }

    fn verify_certificate(&mut self, transcript: &CipherSuite::Hash, cert: CertificateRef) -> Result<(), TlsError> {
        let checked = self.keep(transcript, &cert);
        self.note(checked, TlsError::InvalidCertificate)
    }

    fn verify_signature(&mut self, verify: CertificateVerifyRef) -> Result<(), TlsError> {
        let checked = match &self.leaf {
            Some(leaf) if !self.verified => {
                check_signature(leaf, verify.signature_scheme, &self.transcript, verify.signature)
            }
            _ => Err(Rejected::OutOfTurn),
        };
        self.verified = checked.is_ok();
        self.note(checked, TlsError::InvalidSignature)
    }
}

impl<CipherSuite: TlsCipherSuite> Verifier<'_, CipherSuite> {
    /// Check `cert`, and keep its leaf and `transcript`'s hash for the
    /// signature.
    fn keep(&mut self, transcript: &CipherSuite::Hash, cert: &CertificateRef) -> Result<(), Rejected> {
        if self.leaf.is_some() {
            return Err(Rejected::OutOfTurn);
        }
        let mut chain: Vec<&[u8], CHAIN> = Vec::new();
        for entry in &cert.entries {
            let CertificateEntryRef::X509(der) = entry else { return Err(Rejected::Malformed) };
            chain.push(der).map_err(|_| Rejected::Malformed)?;
        }
        if let Trust::Roots(roots) = self.trust {
            check_chain(&chain, &self.host, self.now_s, roots)?;
        }
        let leaf = chain.first().ok_or(Rejected::Malformed)?;
        self.leaf = Some(Vec::from_slice(leaf).map_err(|_| Rejected::TooLarge)?);
        self.transcript = Vec::from_slice(&transcript.clone().finalize()).map_err(|_| Rejected::Malformed)?;
        Ok(())
    }
}

/// What `embedded-tls` asks of the platform for a handshake: random
/// numbers, and the [`Verifier`].
pub struct Provider<'r, Rng, CipherSuite> {
    rng: Rng,
    verifier: Verifier<'r, CipherSuite>,
}

impl<'r, Rng, CipherSuite> Provider<'r, Rng, CipherSuite> {
    /// Random numbers from `rng` (a true random source), the server checked
    /// by `verifier`.
    pub const fn new(rng: Rng, verifier: Verifier<'r, CipherSuite>) -> Self {
        Provider { rng, verifier }
    }

    /// Whether the server was checked and held: the only sign that a
    /// handshake `embedded-tls` completed may be trusted.
    pub const fn verified(&self) -> bool {
        self.verifier.verified()
    }

    /// Why the server was not taken, if it was not.
    pub const fn rejected(&self) -> Option<Rejected> {
        self.verifier.rejected()
    }
}

impl<Rng: CryptoRngCore, CipherSuite: TlsCipherSuite> CryptoProvider for Provider<'_, Rng, CipherSuite> {
    type CipherSuite = CipherSuite;
    type Signature = &'static [u8];

    fn rng(&mut self) -> impl CryptoRngCore {
        &mut self.rng
    }

    fn verifier(&mut self) -> Result<&mut impl TlsVerifier<CipherSuite>, TlsError> {
        Ok(&mut self.verifier)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_tls::{Aes128GcmSha256, Sha256};
    use p256::ecdsa::signature::Signer as _;

    use crate::roots;

    const ROOT: &[u8] = include_bytes!("../tests/data/root.der");
    const INTERMEDIATE: &[u8] = include_bytes!("../tests/data/intermediate.der");
    const LEAF: &[u8] = include_bytes!("../tests/data/leaf.der");
    const LEAF_KEY: &[u8; 32] = include_bytes!("../tests/data/leaf.key");
    const ATTACKER: &[u8] = include_bytes!("../tests/data/attacker.der");
    const FORGED: &[u8] = include_bytes!("../tests/data/forged.der");
    const OTHER_ROOT: &[u8] = include_bytes!("../tests/data/other-root.der");
    const TEST_ROOTS: &[&[u8]] = &[ROOT];

    /// 01.06.2027, within the test chain's ten years.
    const NOW: u64 = 1_811_808_000;
    const HOST: &str = "broker.example.test";
    const P256: SignatureScheme = SignatureScheme::EcdsaSecp256r1Sha256;

    fn check(chain: &[&[u8]], host: &str, now_s: u64) -> Result<(), Rejected> {
        check_chain(chain, host, now_s, TEST_ROOTS)
    }

    #[test]
    fn a_chain_to_the_root_for_the_host_holds() {
        assert_eq!(check(&[LEAF, INTERMEDIATE], HOST, NOW), Ok(()));
        assert_eq!(check(&[LEAF, INTERMEDIATE, ROOT], HOST, NOW), Ok(()), "the root sent too");
    }

    #[test]
    fn anything_else_is_refused_and_says_why() {
        assert_eq!(check(&[LEAF, INTERMEDIATE], "example.test", NOW), Err(Rejected::WrongName));
        assert_eq!(check(&[LEAF, INTERMEDIATE], "a.b.example.test", NOW), Err(Rejected::WrongName));
        assert_eq!(check_chain(&[LEAF, INTERMEDIATE], HOST, NOW, &[OTHER_ROOT]), Err(Rejected::UnknownIssuer));
        assert_eq!(check_chain(&[LEAF, INTERMEDIATE, ROOT], HOST, NOW, roots::ALL), Err(Rejected::UnknownIssuer));
        assert_eq!(check(&[LEAF], HOST, NOW), Err(Rejected::UnknownIssuer), "no intermediate");
        let in_2040 = 2_208_988_800;
        assert_eq!(check(&[LEAF, INTERMEDIATE], HOST, in_2040), Err(Rejected::Expired));
        let in_2020 = 1_577_836_800;
        assert_eq!(check(&[LEAF, INTERMEDIATE], HOST, in_2020), Err(Rejected::NotValidYet));
        assert_eq!(check(&[&LEAF[..100], INTERMEDIATE], HOST, NOW), Err(Rejected::Malformed));
        assert_eq!(check(&[], HOST, NOW), Err(Rejected::Malformed));
    }

    #[test]
    fn a_certificate_that_is_no_ca_cannot_vouch_for_another() {
        // The attack embedded-tls's own verifier lets through: a leaf for
        // any name, signed with the key of a leaf the CA issued for
        // another.
        assert_eq!(check(&[ATTACKER, INTERMEDIATE], "mallory.test", NOW), Ok(()), "a valid leaf itself");
        assert!(check(&[FORGED, ATTACKER, INTERMEDIATE], HOST, NOW).is_err());
    }

    /// The test leaf's `CertificateVerify` over `transcript`.
    fn signed(transcript: &[u8]) -> p256::ecdsa::DerSignature {
        let key = p256::ecdsa::SigningKey::from_slice(LEAF_KEY).unwrap();
        let mut message = [b' '; 64].to_vec();
        message.extend_from_slice(CONTEXT);
        message.extend_from_slice(transcript);
        let signature: p256::ecdsa::Signature = key.sign(&message);
        signature.to_der()
    }

    #[test]
    fn the_server_must_hold_its_certificates_key() {
        let transcript = [7u8; 32];
        let signature = signed(&transcript);
        assert_eq!(check_signature(LEAF, P256, &transcript, signature.as_bytes()), Ok(()));
        assert_eq!(check_signature(LEAF, P256, &[8u8; 32], signature.as_bytes()), Err(Rejected::NotItsKey));
        assert_eq!(check_signature(ATTACKER, P256, &transcript, signature.as_bytes()), Err(Rejected::NotItsKey));
        let rsa = SignatureScheme::RsaPssRsaeSha256;
        assert_eq!(check_signature(LEAF, rsa, &transcript, signature.as_bytes()), Err(Rejected::UnsupportedScheme));
    }

    /// The handshake's calls: the certificate message `chain` with the
    /// transcript so far, then the signature over that transcript.
    fn handshake(
        v: &mut Verifier<'_, Aes128GcmSha256>,
        chain: &[&'static [u8]],
        signature: &[u8],
    ) -> Result<(), TlsError> {
        TlsVerifier::<Aes128GcmSha256>::set_hostname_verification(v, HOST)?;
        let transcript = Sha256::new_with_prefix(b"ClientHello ServerHello Certificate");
        let mut cert = CertificateRef::with_context(&[]);
        for &der in chain {
            cert.add(CertificateEntryRef::X509(der)).unwrap();
        }
        v.verify_certificate(&transcript, cert)?;
        TlsVerifier::<Aes128GcmSha256>::verify_signature(v, CertificateVerifyRef { signature_scheme: P256, signature })
    }

    fn transcript() -> [u8; 32] {
        Sha256::new_with_prefix(b"ClientHello ServerHello Certificate").finalize().into()
    }

    #[test]
    fn a_server_with_a_good_chain_and_its_key_is_verified() {
        let mut v = Verifier::new(HOST, NOW, Trust::Roots(TEST_ROOTS)).unwrap();
        assert!(!v.verified(), "nothing checked yet");
        let signature = signed(&transcript());
        assert!(handshake(&mut v, &[LEAF, INTERMEDIATE], signature.as_bytes()).is_ok());
        assert_eq!((v.verified(), v.rejected()), (true, None));
        let again = CertificateVerifyRef { signature_scheme: P256, signature: signature.as_bytes() };
        assert!(TlsVerifier::<Aes128GcmSha256>::verify_signature(&mut v, again).is_err());
        assert_eq!((v.verified(), v.rejected()), (false, Some(Rejected::OutOfTurn)), "a second signature undoes it");
    }

    #[test]
    fn a_server_is_not_verified_by_a_copied_certificate_or_a_wrong_turn() {
        // The real server's certificate, sent by one that does not hold its key.
        let mut v = Verifier::new(HOST, NOW, Trust::Roots(TEST_ROOTS)).unwrap();
        let other = signed(&[0u8; 32]);
        assert!(handshake(&mut v, &[LEAF, INTERMEDIATE], other.as_bytes()).is_err());
        assert_eq!((v.verified(), v.rejected()), (false, Some(Rejected::NotItsKey)));

        let mut v = Verifier::new(HOST, NOW, Trust::Roots(roots::ALL)).unwrap();
        let signature = signed(&transcript());
        assert!(handshake(&mut v, &[LEAF, INTERMEDIATE], signature.as_bytes()).is_err());
        assert_eq!((v.verified(), v.rejected()), (false, Some(Rejected::UnknownIssuer)), "not under a real root");

        let mut v = Verifier::<Aes128GcmSha256>::new(HOST, NOW, Trust::Roots(TEST_ROOTS)).unwrap();
        let early = CertificateVerifyRef { signature_scheme: P256, signature: signature.as_bytes() };
        assert!(TlsVerifier::<Aes128GcmSha256>::verify_signature(&mut v, early).is_err());
        assert_eq!(v.rejected(), Some(Rejected::OutOfTurn), "a signature before a certificate");

        let mut v = Verifier::new(HOST, NOW, Trust::Roots(TEST_ROOTS)).unwrap();
        assert!(TlsVerifier::<Aes128GcmSha256>::set_hostname_verification(&mut v, "other.test").is_err());
        assert!(Verifier::<Aes128GcmSha256>::new(&"x".repeat(HOST_BYTES + 1), NOW, Trust::Roots(TEST_ROOTS)).is_none());
    }

    #[test]
    fn an_owners_root_is_trusted_beside_the_others_and_a_bad_one_vouches_for_nothing() {
        let with_own: &[&[u8]] = &[roots::ISRG_ROOT_X2, ROOT];
        assert_eq!(check_chain(&[LEAF, INTERMEDIATE], HOST, NOW, with_own), Ok(()));
        let broken: &[&[u8]] = &[b"not a certificate", ROOT];
        assert_eq!(check_chain(&[LEAF, INTERMEDIATE], HOST, NOW, broken), Ok(()), "the good root still counts");
        let only_broken: &[&[u8]] = &[b"not a certificate"];
        assert_eq!(check_chain(&[LEAF, INTERMEDIATE], HOST, NOW, only_broken), Err(Rejected::UnknownIssuer));
    }

    #[test]
    fn trusting_anyone_skips_the_chain_but_not_the_key() {
        let signature = signed(&transcript());
        // A chain under no trusted root, for another name: taken.
        let mut v = Verifier::new("anything.test", NOW, Trust::Anyone).unwrap();
        TlsVerifier::<Aes128GcmSha256>::set_hostname_verification(&mut v, "anything.test").unwrap();
        let transcript = Sha256::new_with_prefix(b"ClientHello ServerHello Certificate");
        let mut cert = CertificateRef::with_context(&[]);
        cert.add(CertificateEntryRef::X509(LEAF)).unwrap();
        v.verify_certificate(&transcript, cert).unwrap();
        let verify = CertificateVerifyRef { signature_scheme: P256, signature: signature.as_bytes() };
        TlsVerifier::<Aes128GcmSha256>::verify_signature(&mut v, verify).unwrap();
        assert!(v.verified());
        // A server without the certificate's key: still refused.
        let mut v = Verifier::new(HOST, NOW, Trust::Anyone).unwrap();
        let other = signed(&[0u8; 32]);
        assert!(handshake(&mut v, &[LEAF], other.as_bytes()).is_err());
        assert_eq!((v.verified(), v.rejected()), (false, Some(Rejected::NotItsKey)));
    }
}
