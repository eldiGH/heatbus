//! TLS for the root (§13; a proposal, 16.12.2026): what `embedded-tls`'s
//! TLS 1.3 client needs from us to talk to an MQTT broker safely. No I/O,
//! no heap.
//!
//! `embedded-tls` does the handshake and the records; it leaves checking
//! the server to a [`embedded_tls::TlsVerifier`]. Its own verifier is not
//! used: it checks each certificate's signature by the next, but not that
//! an issuer is a CA, so any certificate a public CA issued could vouch for
//! any name. [`verify::Verifier`] has `rustls-webpki` build the path to a
//! trusted root instead (issuers, CA flags, validity, the server's name),
//! with ECDSA from RustCrypto ([`ecdsa`]), and checks that the server holds
//! its certificate's key. The roots trusted are in [`roots`].
//!
//! [`release`] checks a release's signature with the same P-256, for the
//! root (§12.7). [`own`] reads a certificate of the owner's own for the
//! admin page, and its key.
//!
//! The contract with the platform:
//!
//! - it gives the time, as Unix seconds, when the connection opens: a
//!   certificate's validity cannot be checked without it;
//! - it gives a [`verify::Provider`] by `&mut` to `embedded-tls`'s `open`,
//!   and takes the connection as open only where [`verify::Provider::verified`]
//!   says so after it: `embedded-tls` lets a handshake through that never
//!   called the verifier.
#![no_std]

#[cfg(feature = "server")]
extern crate alloc;

pub mod ecdsa;
pub mod own;
pub mod release;
pub mod roots;
#[cfg(feature = "server")]
pub mod server;
pub mod verify;
