//! The owner's root certificate for the MQTT broker, as files and backups
//! hold it: PEM or DER in, checked as the root's TLS client will use it
//! (`heatbus_tls::roots::check_root`); PEM out, and its SHA-256
//! fingerprint, to compare with the CA's.

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use heatbus_node::network::ca::CA_BYTES;
use heatbus_tls::roots::check_root;
use heatbus_tls::verify::Rejected;
use sha2::{Digest, Sha256};

/// PEM's first line for a certificate.
const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
/// And its last.
const END: &str = "-----END CERTIFICATE-----";

/// The certificate in the file at `path`, PEM (its first certificate) or
/// DER, if the root can trust it.
pub fn load(path: &str) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {path}"))?;
    let der = match std::str::from_utf8(&bytes) {
        Ok(text) if text.contains(BEGIN) => from_pem(text)?,
        _ => bytes,
    };
    checked(der).with_context(|| format!("{path}: not a root the coordinator can trust"))
}

/// `der`, if the root can trust it and it fits.
pub fn checked(der: Vec<u8>) -> Result<Vec<u8>> {
    match check_root(&der) {
        Ok(()) => {}
        Err(Rejected::UnsupportedScheme) => {
            bail!("its key is not ECDSA (P-256 or P-384); an RSA CA cannot be checked by the coordinator")
        }
        Err(_) => bail!("not an X.509 certificate"),
    }
    ensure!(der.len() <= CA_BYTES, "{} bytes, the coordinator holds at most {CA_BYTES}", der.len());
    Ok(der)
}

/// The DER of the first certificate in `text`.
pub fn from_pem(text: &str) -> Result<Vec<u8>> {
    let start = text.find(BEGIN).ok_or_else(|| anyhow!("no {BEGIN}"))? + BEGIN.len();
    let end = text[start..].find(END).ok_or_else(|| anyhow!("no {END}"))? + start;
    let base64: String = text[start..end].chars().filter(|c| !c.is_whitespace()).collect();
    STANDARD.decode(base64).context("its base64")
}

/// `der` as PEM.
pub fn to_pem(der: &[u8]) -> String {
    let base64 = STANDARD.encode(der);
    let lines: Vec<&str> = base64.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap_or_default()).collect();
    format!("{BEGIN}\n{}\n{END}\n", lines.join("\n"))
}

/// `der`'s SHA-256 fingerprint, as `openssl x509 -fingerprint -sha256`
/// shows it.
pub fn fingerprint(der: &[u8]) -> String {
    fingerprint_of(&Sha256::digest(der))
}

/// A SHA-256 `digest` as `openssl x509 -fingerprint -sha256` and browsers
/// show a fingerprint: hex bytes between colons.
pub fn fingerprint_of(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &[u8] = include_bytes!("../../../crates/tls/tests/data/root.der");
    const RSA: &[u8] = include_bytes!("../../../crates/tls/tests/data/rsa-root.der");

    #[test]
    fn a_root_goes_through_pem_and_back_and_is_checked() {
        let pem = to_pem(ROOT);
        assert!(pem.starts_with(BEGIN) && pem.lines().all(|l| l.len() <= 64));
        assert_eq!(from_pem(&format!("# a comment\n{pem}")).unwrap(), ROOT);
        assert_eq!(checked(ROOT.to_vec()).unwrap(), ROOT);
        let rsa = checked(RSA.to_vec()).unwrap_err().to_string();
        assert!(rsa.contains("not ECDSA"), "{rsa}");
        assert!(checked(b"text".to_vec()).is_err());
        assert_eq!(fingerprint(b"").len(), 32 * 3 - 1);
    }
}
