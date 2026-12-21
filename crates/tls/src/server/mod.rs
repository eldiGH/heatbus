//! The admin page's TLS 1.3 server (§4.9; owner, 16.12.2026: audited
//! protocol code, its heap confined to the network's core): rustls, with
//! its cryptography from RustCrypto ([`crypto`]). Behind the `server`
//! feature, the one part of this crate that needs a heap.
//!
//! The contract with the platform:
//! - it gives a [`crypto::Secp256r1`] in a `static`, drawing on its hardware
//!   random number generator;
//! - it gives the time, which rustls asks for but a server without session
//!   tickets or client certificates never depends on;
//! - it runs each connection through rustls's `UnbufferedServerConnection`
//!   (the only one without `std`), on a heap no other part of the board
//!   allocates from.

pub mod cert;
pub mod crypto;
pub mod hello;
pub mod stream;

use alloc::sync::Arc;
use alloc::vec::Vec;

use rustls::pki_types::CertificateDer;
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::time_provider::TimeProvider;
use rustls::{Error, ServerConfig};

/// The protocol offered over TLS (ALPN): HTTP/1.1 only.
pub const ALPN: &[u8] = b"http/1.1";

/// A server's configuration: TLS 1.3 only, no client certificates, no
/// session tickets (each connection a full handshake, and nothing kept
/// between them), the certificate `chain` (the server's first) for `key`.
pub fn config(
    kx: &'static crypto::Secp256r1,
    time: Arc<dyn TimeProvider>,
    chain: Vec<CertificateDer<'static>>,
    key: crypto::P256Signing,
) -> Result<ServerConfig, Error> {
    let certified = CertifiedKey::new(chain, Arc::new(key));
    certified.keys_match()?;
    let mut config = ServerConfig::builder_with_details(Arc::new(crypto::provider(kx)), time)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(SingleCertAndKey::from(certified)));
    config.send_tls13_tickets = 0;
    // A chain of the owner's own makes the handshake's flight longer than the
    // stream's buffer for records going out.
    config.max_fragment_size = Some(stream::FRAGMENT);
    config.alpn_protocols = alloc::vec![ALPN.to_vec()];
    Ok(config)
}

#[cfg(test)]
pub(crate) mod tests {
    extern crate std;

    use super::*;
    use alloc::boxed::Box;
    use rustls::pki_types::{ServerName, UnixTime};
    use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConnection};
    use std::io::{Read, Write};

    #[derive(Debug)]
    struct Now;

    impl TimeProvider for Now {
        fn current_time(&self) -> Option<UnixTime> {
            Some(UnixTime::now())
        }
    }

    /// rustls's `ring` provider, a stock one that builds without `CMake`;
    /// that it lacks post-quantum groups does not matter here.
    #[expect(deprecated, reason = "deprecated only for lacking post-quantum key exchange")]
    pub(crate) fn ring() -> rustls::crypto::CryptoProvider {
        rustls::crypto::ring::default_provider()
    }

    /// A key exchange drawing on ring's random numbers, in a test.
    static KX: std::sync::LazyLock<crypto::Secp256r1> =
        std::sync::LazyLock::new(|| crypto::Secp256r1::new(ring().secure_random));

    fn data(name: &str) -> Vec<u8> {
        std::fs::read(std::format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// The test chain's leaf, *.example.test, with its intermediate, and its key.
    pub(crate) fn server_config() -> ServerConfig {
        let chain = alloc::vec![CertificateDer::from(data("leaf.der")), CertificateDer::from(data("intermediate.der"))];
        let key = p256::ecdsa::SigningKey::from_slice(&data("leaf.key")).unwrap();
        config(&KX, Arc::new(Now), chain, crypto::P256Signing(key)).unwrap()
    }

    /// [`server_config`] with `more` bytes of certificates behind its chain,
    /// roots nothing here is under, which a client leaves aside.
    pub(crate) fn server_config_padded(more: usize) -> ServerConfig {
        let mut chain =
            alloc::vec![CertificateDer::from(data("leaf.der")), CertificateDer::from(data("intermediate.der"))];
        let mut added = 0;
        while added < more {
            let der = data("other-root.der");
            added += der.len();
            chain.push(CertificateDer::from(der));
        }
        let key = p256::ecdsa::SigningKey::from_slice(&data("leaf.key")).unwrap();
        config(&KX, Arc::new(Now), chain, crypto::P256Signing(key)).unwrap()
    }

    /// The server with `chain` and its leaf's `key`.
    pub(crate) fn server_config_with(chain: Vec<CertificateDer<'static>>, key: crypto::P256Signing) -> ServerConfig {
        config(&KX, Arc::new(Now), chain, key).unwrap()
    }

    /// A handshake of `client` with `server`, the client asking for `name`.
    pub(crate) fn handshake(
        client: &Arc<ClientConfig>,
        server: &Arc<ServerConfig>,
        name: ServerName<'static>,
    ) -> Result<(), Error> {
        let mut c = ClientConnection::new(client.clone(), name).unwrap();
        let mut s = ServerConnection::new(server.clone()).unwrap();
        pump(&mut c, &mut s)
    }

    /// A client from rustls's `ring` provider, trusting the test root.
    pub(crate) fn client_config() -> ClientConfig {
        client(ring())
    }

    /// A client from `provider`, trusting the test root.
    fn client(provider: rustls::crypto::CryptoProvider) -> ClientConfig {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(data("root.der"))).unwrap();
        let mut c = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        c.alpn_protocols = alloc::vec![b"h2".to_vec(), ALPN.to_vec()];
        c
    }

    /// Shuttle records between the two until neither has anything to send.
    fn pump(c: &mut ClientConnection, s: &mut ServerConnection) -> Result<(), Error> {
        loop {
            let mut buf = Vec::new();
            c.write_tls(&mut buf).unwrap();
            let mut moved = !buf.is_empty();
            let mut r = &buf[..];
            while !r.is_empty() {
                s.read_tls(&mut r).unwrap();
                s.process_new_packets()?;
            }
            let mut buf = Vec::new();
            s.write_tls(&mut buf).unwrap();
            moved |= !buf.is_empty();
            let mut r = &buf[..];
            while !r.is_empty() {
                c.read_tls(&mut r).unwrap();
                c.process_new_packets()?;
            }
            if !moved {
                return Ok(());
            }
        }
    }

    fn connect(provider: rustls::crypto::CryptoProvider) -> (ClientConnection, ServerConnection) {
        let name = ServerName::try_from("heatbus.example.test").unwrap();
        let mut c = ClientConnection::new(Arc::new(client(provider)), name).unwrap();
        let mut s = ServerConnection::new(Arc::new(server_config())).unwrap();
        pump(&mut c, &mut s).unwrap();
        (c, s)
    }

    #[test]
    fn a_stock_client_completes_a_handshake_and_both_sides_read_what_the_other_wrote() {
        let (mut c, mut s) = connect(ring());
        assert!(!c.is_handshaking() && !s.is_handshaking());
        assert_eq!(c.protocol_version(), Some(rustls::ProtocolVersion::TLSv1_3));
        assert_eq!(c.negotiated_cipher_suite().unwrap().suite(), rustls::CipherSuite::TLS13_AES_128_GCM_SHA256);
        assert_eq!(c.alpn_protocol(), Some(ALPN));

        // Records of every size up to the largest, both ways.
        for len in [0, 1, 17, 1000, 16384, 20000] {
            let sent: Vec<u8> = (0..len).map(|i| u8::try_from(i * 31 % 251).unwrap()).collect();
            c.writer().write_all(&sent).unwrap();
            pump(&mut c, &mut s).unwrap();
            let mut got = alloc::vec![0; len];
            if len > 0 {
                s.reader().read_exact(&mut got).unwrap();
            }
            assert_eq!(got, sent);
            s.writer().write_all(&sent).unwrap();
            pump(&mut c, &mut s).unwrap();
            if len > 0 {
                c.reader().read_exact(&mut got).unwrap();
            }
            assert_eq!(got, sent);
        }
    }

    #[test]
    fn a_client_offering_only_x25519_is_asked_to_retry_with_p256() {
        let mut ring = ring();
        // Chrome's way: a key share for X25519 first, P-256 only listed.
        ring.kx_groups = alloc::vec![rustls::crypto::ring::kx_group::X25519, rustls::crypto::ring::kx_group::SECP256R1];
        let (c, s) = connect(ring);
        assert!(!c.is_handshaking() && !s.is_handshaking());
        assert_eq!(c.negotiated_key_exchange_group().unwrap().name(), rustls::NamedGroup::secp256r1);
    }

    #[test]
    fn a_tampered_record_ends_the_connection() {
        let (mut c, mut s) = connect(ring());
        c.writer().write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut buf = Vec::new();
        c.write_tls(&mut buf).unwrap();
        let last = buf.len() - 1;
        buf[last] ^= 1;
        s.read_tls(&mut &buf[..]).unwrap();
        assert_eq!(s.process_new_packets().unwrap_err(), Error::DecryptError);
    }

    #[test]
    fn a_tls12_only_client_is_refused() {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(data("root.der"))).unwrap();
        let c = ClientConfig::builder_with_provider(Arc::new(ring()))
            .with_protocol_versions(&[&rustls::version::TLS12])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from("heatbus.example.test").unwrap();
        let mut c = ClientConnection::new(Arc::new(c), name).unwrap();
        let mut s = ServerConnection::new(Arc::new(server_config())).unwrap();
        assert!(pump(&mut c, &mut s).is_err());
    }

    #[test]
    fn a_key_that_does_not_match_the_certificate_is_refused() {
        let chain = alloc::vec![CertificateDer::from(data("leaf.der"))];
        let other = p256::ecdsa::SigningKey::from_slice(&[7; 32]).unwrap();
        let refused = config(&KX, Arc::new(Now), chain, crypto::P256Signing(other));
        assert!(refused.is_err());
        let _: Box<dyn TimeProvider> = Box::new(Now);
    }
}
