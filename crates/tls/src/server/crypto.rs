//! rustls's cryptography from RustCrypto: one cipher suite,
//! `TLS13_AES_128_GCM_SHA256`, one key exchange group, `secp256r1`, and
//! ECDSA P-256 with SHA-256 to sign with. rustls's own providers need C or
//! assembly that does not build for the RP2350, and the pure Rust one is
//! not released yet, so this is the glue, the same primitives the broker's
//! client already uses. Every operation is RustCrypto's; this module only
//! puts them behind rustls's traits, as rustls's `ring` provider does.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes128Gcm, KeyInit, Nonce as GcmNonce, Tag};
use hmac::{Hmac, Mac};
use p256::ecdsa::signature::Signer as _;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use rustls::crypto::cipher::{
    AeadKey, InboundOpaqueMessage, InboundPlainMessage, Iv, MessageDecrypter, MessageEncrypter, Nonce,
    OutboundOpaqueMessage, OutboundPlainMessage, PrefixedPayload, Tls13AeadAlgorithm, UnsupportedOperationError,
    make_tls13_aad,
};
use rustls::crypto::tls13::HkdfUsingHmac;
use rustls::crypto::{
    ActiveKeyExchange, CipherSuiteCommon, CryptoProvider, KeyProvider, SecureRandom, SharedSecret, SupportedKxGroup,
    WebPkiSupportedAlgorithms, hash, hmac as rhmac,
};
use rustls::pki_types::PrivateKeyDer;
use rustls::sign::{Signer, SigningKey};
use rustls::{
    CipherSuite, ConnectionTrafficSecrets, ContentType, Error, NamedGroup, PeerMisbehaved, ProtocolVersion,
    SignatureAlgorithm, SignatureScheme, SupportedCipherSuite, Tls13CipherSuite,
};
use sha2_0_10::{Digest, Sha256};

use crate::ecdsa;

/// The provider: what [`rustls::ServerConfig`] is built from, its key
/// exchange drawing on the platform's source of random numbers.
pub fn provider(kx: &'static Secp256r1) -> CryptoProvider {
    CryptoProvider {
        cipher_suites: alloc::vec![TLS13_AES_128_GCM_SHA256],
        kx_groups: alloc::vec![kx],
        signature_verification_algorithms: VERIFY,
        secure_random: kx.random,
        key_provider: &P256Keys,
    }
}

/// The one cipher suite.
pub const TLS13_AES_128_GCM_SHA256: SupportedCipherSuite = SupportedCipherSuite::Tls13(&Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_AES_128_GCM_SHA256,
        hash_provider: &Sha256Hash,
        // RFC 8446 §5.5: 2^24.5 full records for AES-GCM; rustls's ring provider uses 2^24.
        confidentiality_limit: 1 << 24,
    },
    hkdf_provider: &HkdfUsingHmac(&HmacSha256),
    aead_alg: &Aes128GcmAead,
    quic: None,
});

/// Signatures rustls checks with webpki: none here, as the server asks no
/// client for a certificate, but the provider must name some.
const VERIFY: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: ecdsa::ALL,
    mapping: &[
        (SignatureScheme::ECDSA_NISTP256_SHA256, &[&ecdsa::P256Sha256]),
        (SignatureScheme::ECDSA_NISTP384_SHA384, &[&ecdsa::P384Sha384]),
    ],
};

/// SHA-256.
struct Sha256Hash;

impl hash::Hash for Sha256Hash {
    fn start(&self) -> Box<dyn hash::Context> {
        Box::new(Sha256Context(Sha256::new()))
    }

    fn hash(&self, data: &[u8]) -> hash::Output {
        hash::Output::new(&Sha256::digest(data))
    }

    fn output_len(&self) -> usize {
        32
    }

    fn algorithm(&self) -> hash::HashAlgorithm {
        hash::HashAlgorithm::SHA256
    }
}

/// A SHA-256 under way.
struct Sha256Context(Sha256);

impl hash::Context for Sha256Context {
    fn fork_finish(&self) -> hash::Output {
        hash::Output::new(&self.0.clone().finalize())
    }

    fn fork(&self) -> Box<dyn hash::Context> {
        Box::new(Sha256Context(self.0.clone()))
    }

    fn finish(self: Box<Self>) -> hash::Output {
        hash::Output::new(&self.0.finalize())
    }

    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
}

/// HMAC-SHA-256, from which rustls derives HKDF.
struct HmacSha256;

impl rhmac::Hmac for HmacSha256 {
    fn with_key(&self, key: &[u8]) -> Box<dyn rhmac::Key> {
        Box::new(HmacKey(<Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes a key of any length")))
    }

    fn hash_output_len(&self) -> usize {
        32
    }
}

/// An HMAC-SHA-256 key.
struct HmacKey(Hmac<Sha256>);

impl rhmac::Key for HmacKey {
    fn sign_concat(&self, first: &[u8], middle: &[&[u8]], last: &[u8]) -> rhmac::Tag {
        let mut mac = self.0.clone();
        mac.update(first);
        for m in middle {
            mac.update(m);
        }
        mac.update(last);
        rhmac::Tag::new(&mac.finalize().into_bytes())
    }

    fn tag_len(&self) -> usize {
        32
    }
}

/// AES-128-GCM for TLS 1.3's records (RFC 8446 §5.2).
struct Aes128GcmAead;

impl Tls13AeadAlgorithm for Aes128GcmAead {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        Box::new(Gcm { cipher: cipher(&key), iv })
    }

    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        Box::new(Gcm { cipher: cipher(&key), iv })
    }

    fn key_len(&self) -> usize {
        16
    }

    fn extract_keys(&self, key: AeadKey, iv: Iv) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Ok(ConnectionTrafficSecrets::Aes128Gcm { key, iv })
    }
}

/// The cipher for `key`, which rustls gives at the suite's key length.
fn cipher(key: &AeadKey) -> Aes128Gcm {
    Aes128Gcm::new_from_slice(key.as_ref()).expect("rustls gives AES-128 a 16-byte key")
}

/// One direction's record protection.
struct Gcm {
    cipher: Aes128Gcm,
    iv: Iv,
}

/// GCM's tag.
const TAG_LEN: usize = 16;

impl MessageEncrypter for Gcm {
    fn encrypt(&mut self, msg: OutboundPlainMessage<'_>, seq: u64) -> Result<OutboundOpaqueMessage, Error> {
        let total = self.encrypted_payload_len(msg.payload.len());
        let mut payload = PrefixedPayload::with_capacity(total);
        payload.extend_from_chunks(&msg.payload);
        payload.extend_from_slice(&msg.typ.to_array());
        let nonce = Nonce::new(&self.iv, seq).0;
        let tag = self
            .cipher
            .encrypt_in_place_detached(GcmNonce::from_slice(&nonce), &make_tls13_aad(total), payload.as_mut())
            .map_err(|_| Error::EncryptError)?;
        payload.extend_from_slice(&tag);
        // RFC 8446 §5.1: every protected record says TLS 1.2.
        Ok(OutboundOpaqueMessage::new(ContentType::ApplicationData, ProtocolVersion::TLSv1_2, payload))
    }

    fn encrypted_payload_len(&self, payload_len: usize) -> usize {
        payload_len + 1 + TAG_LEN
    }
}

impl MessageDecrypter for Gcm {
    fn decrypt<'a>(&mut self, mut msg: InboundOpaqueMessage<'a>, seq: u64) -> Result<InboundPlainMessage<'a>, Error> {
        let payload = &mut msg.payload;
        let Some(plain_len) = payload.len().checked_sub(TAG_LEN) else {
            return Err(Error::DecryptError);
        };
        let aad = make_tls13_aad(payload.len());
        let nonce = Nonce::new(&self.iv, seq).0;
        let (plain, tag) = payload.split_at_mut(plain_len);
        let tag = Tag::clone_from_slice(tag);
        self.cipher
            .decrypt_in_place_detached(GcmNonce::from_slice(&nonce), &aad, plain, &tag)
            .map_err(|_| Error::DecryptError)?;
        payload.truncate(plain_len);
        let message = msg.into_tls13_unpadded_message()?;
        if message.typ == ContentType::Handshake && !expected(message.payload) {
            return Err(Error::General("a handshake message no client sends here".into()));
        }
        Ok(message)
    }
}

/// Whether an encrypted record's handshake `messages` are what a client may
/// send a server that asks it for no certificate and takes no early data:
/// one Finished, or one `KeyUpdate`, whole. rustls would unpack any other
/// message into the heap before refusing it: a certificate list of one full
/// record, sent by a client nobody checked, asks for more than the board has
/// (found in review, 17.12.2026). This is the only place that sees them
/// first, and the server the only user of this provider.
fn expected(messages: &[u8]) -> bool {
    /// `HandshakeType`s (RFC 8446 §B.3).
    const FINISHED: u8 = 20;
    const KEY_UPDATE: u8 = 24;
    match messages {
        // SHA-256's verify_data.
        [FINISHED, 0, 0, 32, data @ ..] => data.len() == 32,
        [KEY_UPDATE, 0, 0, 1, data @ ..] => data.len() == 1,
        _ => false,
    }
}

/// ECDHE over P-256 (RFC 8446 §4.2.8.2, §7.4.2), the one key exchange
/// group, with the source of random numbers its keys are drawn from: the
/// platform's, a CSPRNG seeded from hardware, which the provider also gives
/// rustls. A `static` of the platform's, since rustls takes groups as
/// `&'static`.
#[derive(Debug)]
pub struct Secp256r1 {
    random: &'static dyn SecureRandom,
}

impl Secp256r1 {
    /// The group, its keys drawn from `random`.
    pub const fn new(random: &'static dyn SecureRandom) -> Secp256r1 {
        Secp256r1 { random }
    }
}

/// An uncompressed SEC1 point: 0x04, then x and y.
const POINT_LEN: usize = 65;

impl SupportedKxGroup for Secp256r1 {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let secret = loop {
            // A uniformly random scalar: retried in the vanishing case of
            // a value at or past the group's order, or 0.
            let mut bytes = [0; 32];
            self.random.fill(&mut bytes)?;
            if let Ok(secret) = p256::SecretKey::from_slice(&bytes) {
                break secret;
            }
        };
        let point = secret.public_key().to_encoded_point(false);
        let mut public = [0; POINT_LEN];
        public.copy_from_slice(point.as_bytes());
        Ok(Box::new(Exchange { secret, public }))
    }

    fn name(&self) -> NamedGroup {
        NamedGroup::secp256r1
    }
}

/// A key exchange under way: our ephemeral key.
struct Exchange {
    secret: p256::SecretKey,
    public: [u8; POINT_LEN],
}

impl ActiveKeyExchange for Exchange {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        // RFC 8446 §4.2.8.2: uncompressed only; from_sec1_bytes checks the
        // point is on the curve and not the identity.
        if peer.len() != POINT_LEN || peer[0] != 0x04 {
            return Err(PeerMisbehaved::InvalidKeyShare.into());
        }
        let peer = p256::PublicKey::from_sec1_bytes(peer).map_err(|_| Error::from(PeerMisbehaved::InvalidKeyShare))?;
        let shared = p256::ecdh::diffie_hellman(self.secret.to_nonzero_scalar(), peer.as_affine());
        Ok(SharedSecret::from(&shared.raw_secret_bytes()[..]))
    }

    fn pub_key(&self) -> &[u8] {
        &self.public
    }

    fn group(&self) -> NamedGroup {
        NamedGroup::secp256r1
    }
}

/// Loads an ECDSA P-256 key, PKCS#8 or SEC1, for a certificate uploaded.
#[derive(Debug)]
struct P256Keys;

impl KeyProvider for P256Keys {
    fn load_private_key(&self, der: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, Error> {
        use p256::pkcs8::DecodePrivateKey;
        let key = match &der {
            PrivateKeyDer::Pkcs8(k) => p256::ecdsa::SigningKey::from_pkcs8_der(k.secret_pkcs8_der()).ok(),
            PrivateKeyDer::Sec1(k) => p256::SecretKey::from_sec1_der(k.secret_sec1_der()).ok().map(Into::into),
            _ => None,
        };
        let key = key.ok_or_else(|| Error::General("not an ECDSA P-256 key".into()))?;
        Ok(Arc::new(P256Signing(key)))
    }
}

/// The server's key: ECDSA P-256 with SHA-256, deterministic (RFC 6979),
/// so signing draws no random numbers.
#[derive(Clone)]
pub struct P256Signing(pub p256::ecdsa::SigningKey);

impl P256Signing {
    /// The key whose secret scalar is `scalar`, 32 bytes big-endian; `None`
    /// where it is 0 or past the group's order.
    pub fn from_scalar(scalar: &[u8]) -> Option<P256Signing> {
        p256::ecdsa::SigningKey::from_slice(scalar).ok().map(P256Signing)
    }
}

impl core::fmt::Debug for P256Signing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("P256Signing")
    }
}

impl SigningKey for P256Signing {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        offered.contains(&SignatureScheme::ECDSA_NISTP256_SHA256).then(|| Box::new(self.clone()) as Box<dyn Signer>)
    }

    fn public_key(&self) -> Option<rustls::pki_types::SubjectPublicKeyInfoDer<'_>> {
        let point = self.0.verifying_key().to_encoded_point(false);
        Some(rustls::sign::public_key_to_spki(&rustls::pki_types::alg_id::ECDSA_P256, point.as_bytes()))
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::ECDSA
    }
}

impl Signer for P256Signing {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        let signature: p256::ecdsa::Signature = self.0.sign(message);
        Ok(signature.to_der().as_bytes().to_vec())
    }

    fn scheme(&self) -> SignatureScheme {
        SignatureScheme::ECDSA_NISTP256_SHA256
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `payload` encrypted as a record's `typ`, then opened.
    fn opened(typ: ContentType, payload: &[u8]) -> Result<Vec<u8>, Error> {
        let keys = || (AeadKey::from([7; 32]), Iv::new([9; 12]));
        // AES-128 takes 16 bytes of it.
        let new = || Gcm { cipher: Aes128Gcm::new_from_slice(&keys().0.as_ref()[..16]).unwrap(), iv: keys().1 };
        let message = OutboundPlainMessage { typ, version: ProtocolVersion::TLSv1_3, payload: payload.into() };
        let mut record = new().encrypt(message, 0).unwrap().payload.as_ref().to_vec();
        let opaque = InboundOpaqueMessage::new(ContentType::ApplicationData, ProtocolVersion::TLSv1_2, &mut record);
        new().decrypt(opaque, 0).map(|m| m.payload.to_vec())
    }

    #[test]
    fn of_handshake_messages_only_a_whole_finished_or_key_update_is_let_through() {
        let mut finished = alloc::vec![20, 0, 0, 32];
        finished.extend([5; 32]);
        assert_eq!(opened(ContentType::Handshake, &finished).unwrap(), finished);
        assert_eq!(opened(ContentType::Handshake, &[24, 0, 0, 1, 1]).unwrap(), [24, 0, 0, 1, 1]);

        // A certificate list of thousands of empty entries, a hello, a
        // request for certificates, and messages split or joined.
        let mut certificates = alloc::vec![11, 0, 0x3A, 0x9C, 0, 0, 0x3A, 0x98];
        certificates.extend([0; 15_000]);
        let twice = [&finished[..], &finished[..]].concat();
        for message in [&certificates[..], &[1, 0, 0, 0], &[13, 0, 0, 3, 0, 0, 0], &finished[..20], &twice, &[], &[24]]
        {
            assert!(matches!(opened(ContentType::Handshake, message), Err(Error::General(_))), "{:?}", message.first());
        }
        // Data is none of this check's business.
        assert_eq!(opened(ContentType::ApplicationData, &certificates).unwrap(), certificates);
    }
}
