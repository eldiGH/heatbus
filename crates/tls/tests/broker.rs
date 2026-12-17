//! What a hostile broker, or someone in its place, can send the MQTT client:
//! `embedded-tls` run as the coordinator runs it, against a server that
//! completes a genuine handshake and misbehaves around it. The client may
//! end the connection; it must not panic, which on the coordinator stops the
//! network's core.

#![expect(clippy::unwrap_used, reason = "a test's helpers may unwrap as its tests do")]

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes128Gcm, KeyInit, Nonce as GcmNonce};
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use embedded_tls::{Aes128GcmSha256, TlsConfig, TlsConnection, TlsContext};
use heatbus_tls::server::crypto::{P256Signing, TLS13_AES_128_GCM_SHA256};
use heatbus_tls::verify::{Provider, Trust, Verifier};
use p256::elliptic_curve::rand_core;
use rustls::crypto::CryptoProvider;
use rustls::crypto::cipher::{
    AeadKey, Iv, MessageDecrypter, MessageEncrypter, Nonce, OutboundOpaqueMessage, OutboundPlainMessage,
    PrefixedPayload, Tls13AeadAlgorithm, UnsupportedOperationError, make_tls13_aad,
};
use rustls::pki_types::CertificateDer;
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::{ConnectionTrafficSecrets, ContentType, Error, ProtocolVersion, SupportedCipherSuite, Tls13CipherSuite};

/// When the test certificates are valid: 2027-06-01.
const NOW: u64 = 1_811_808_000;

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// The system's random numbers, for the client.
struct Random;

impl rand_core::RngCore for Random {
    fn next_u32(&mut self) -> u32 {
        rand_core::impls::next_u32_via_fill(self)
    }

    fn next_u64(&mut self) -> u64 {
        rand_core::impls::next_u64_via_fill(self)
    }

    fn fill_bytes(&mut self, out: &mut [u8]) {
        ring().secure_random.fill(out).unwrap();
    }

    fn try_fill_bytes(&mut self, out: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(out);
        Ok(())
    }
}

impl rand_core::CryptoRng for Random {}

#[expect(deprecated, reason = "deprecated only for lacking post-quantum key exchange")]
fn ring() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// A blocking socket as the client's transport.
struct Blocking(TcpStream);

impl ErrorType for Blocking {
    type Error = ErrorKind;
}

impl Read for Blocking {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        self.0.read(buf).map_err(|_| ErrorKind::Other)
    }
}

impl Write for Blocking {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
        self.0.write(buf).map_err(|_| ErrorKind::Other)
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

/// AES-128-GCM that encrypts nothing in every record, not even the byte
/// that says what the record holds.
struct Blank;

/// Its records, under one key.
struct BlankRecords(Aes128Gcm, Iv);

impl Tls13AeadAlgorithm for Blank {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        Box::new(BlankRecords(Aes128Gcm::new_from_slice(key.as_ref()).unwrap(), iv))
    }

    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        suite().aead_alg.decrypter(key, iv)
    }

    fn key_len(&self) -> usize {
        16
    }

    fn extract_keys(&self, _: AeadKey, _: Iv) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Err(UnsupportedOperationError)
    }
}

impl MessageEncrypter for BlankRecords {
    fn encrypt(&mut self, msg: OutboundPlainMessage<'_>, seq: u64) -> Result<OutboundOpaqueMessage, Error> {
        let total = self.encrypted_payload_len(msg.payload.len());
        let mut payload = PrefixedPayload::with_capacity(total);
        let nonce = Nonce::new(&self.1, seq).0;
        let tag = self
            .0
            .encrypt_in_place_detached(GcmNonce::from_slice(&nonce), &make_tls13_aad(total), payload.as_mut())
            .map_err(|_| Error::EncryptError)?;
        payload.extend_from_slice(&tag);
        Ok(OutboundOpaqueMessage::new(ContentType::ApplicationData, ProtocolVersion::TLSv1_2, payload))
    }

    fn encrypted_payload_len(&self, _: usize) -> usize {
        16
    }
}

/// The one cipher suite both sides know.
fn suite() -> &'static Tls13CipherSuite {
    let SupportedCipherSuite::Tls13(suite) = TLS13_AES_128_GCM_SHA256 else { panic!("a TLS 1.3 suite") };
    suite
}

/// The coordinator's client against a server with the test chain, its
/// records made by `aead`, which after its handshake sends `after` in the
/// clear: what the client's first read gives, or why it did not connect.
fn connect(aead: &'static dyn Tls13AeadAlgorithm, after: &'static [u8]) -> Result<usize, String> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let common = rustls::crypto::CipherSuiteCommon { ..suite().common };
        let suite = Tls13CipherSuite { common, hkdf_provider: suite().hkdf_provider, aead_alg: aead, quic: None };
        let mut provider = ring();
        provider.cipher_suites = vec![SupportedCipherSuite::Tls13(Box::leak(Box::new(suite)))];
        let chain = vec![CertificateDer::from(data("leaf.der")), CertificateDer::from(data("intermediate.der"))];
        let key = P256Signing::from_scalar(&data("leaf.key")).unwrap();
        let certified = SingleCertAndKey::from(CertifiedKey::new(chain, Arc::new(key)));
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(certified));
        let (mut socket, _) = listener.accept().unwrap();
        let mut connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
        while connection.is_handshaking() {
            if connection.complete_io(&mut socket).is_err() {
                return;
            }
        }
        socket.write_all(after).unwrap();
    });

    let (mut rx, mut tx) = (vec![0; 16640], vec![0; 4096]);
    let root = data("root.der");
    let roots = [&root[..]];
    let socket = Blocking(TcpStream::connect(addr).unwrap());
    let mut tls: TlsConnection<'_, _, Aes128GcmSha256> = TlsConnection::new(socket, &mut rx, &mut tx);
    let verifier = Verifier::new("broker.example.test", NOW, Trust::Roots(&roots)).unwrap();
    let mut provider = Provider::new(Random, verifier);
    let config = TlsConfig::new().with_server_name("broker.example.test");
    let read = embassy_futures::block_on(async {
        tls.open(TlsContext::new(&config, &mut provider)).await.map_err(|e| format!("handshake: {e:?}"))?;
        tls.read(&mut [0; 64]).await.map_err(|e| format!("read: {e:?}"))
    });
    // The server sees the socket close, should it wait still.
    drop(tls);
    server.join().unwrap();
    read
}

#[test]
fn a_record_that_holds_nothing_ends_the_handshake() {
    // Sent before the client has seen any certificate: anyone who answers
    // for the broker can do it.
    let refused = connect(&Blank, &[]).unwrap_err();
    assert!(refused.starts_with("handshake: "), "{refused}");
}

#[test]
fn a_handshake_message_after_the_handshake_ends_the_connection() {
    // EncryptedExtensions, a legal message in the wrong place, in the clear.
    let refused = connect(suite().aead_alg, &[22, 3, 3, 0, 6, 8, 0, 0, 2, 0, 0]).unwrap_err();
    assert!(refused.starts_with("read: "), "{refused}");
}
