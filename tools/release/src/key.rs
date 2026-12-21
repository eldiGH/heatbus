//! The release key (§12.7): making it, signing a coordinator's image with
//! it, and checking a signature against the key the firmware takes
//! (`heatbus_node::update::signature`).
//!
//! The private key is a PKCS#8 PEM file kept outside the repository,
//! readable by its owner alone ([`default_key`]); the public one is
//! `crates/node/src/update/release-key.pub`, which the firmware compiles
//! in. A signature goes beside the image, in `<image>.sig`
//! (`heatbus_modbus_cli::signature_path`), which `modbus-cli update` sends
//! with it.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use heatbus_node::update::Announced;
use heatbus_node::update::signature::{self, KEY_LEN, ReleaseKey, Signed};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};

/// Where the public key lies in the repository, from its root.
pub const PUBLIC_KEY_FILE: &str = "crates/node/src/update/release-key.pub";

/// Where the private key is looked for: `HEATBUS_RELEASE_KEY`, else
/// `release-key.pem` in heatbus's directory of the user's configuration
/// (`$XDG_CONFIG_HOME/heatbus`, or `~/.config/heatbus`).
pub fn default_key() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("HEATBUS_RELEASE_KEY") {
        return Ok(PathBuf::from(path));
    }
    Ok(crate::user_dir("XDG_CONFIG_HOME", ".config")?.join("release-key.pem"))
}

/// A new key from the operating system's random numbers.
pub fn new_key() -> SigningKey {
    SigningKey::random(&mut rand_core::OsRng)
}

/// `key`'s public half, as the firmware takes it.
pub fn public(key: &SigningKey) -> ReleaseKey {
    let point = key.verifying_key().to_encoded_point(false);
    let bytes: [u8; KEY_LEN] = point.as_bytes().try_into().expect("an uncompressed P-256 point is 65 bytes");
    ReleaseKey::new(bytes)
}

/// A public key as `release-key.pub` holds it: its point in hex, a line.
pub fn public_hex(key: &ReleaseKey) -> String {
    let mut hex = key.bytes().iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    hex.push('\n');
    hex
}

/// The public key in `path`, as `release-key.pub` holds it.
pub fn read_public(path: &Path) -> Result<ReleaseKey> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let hex = text.trim_end().as_bytes();
    let digit = |c: u8| char::from(c).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let mut bytes = [0; KEY_LEN];
    ensure!(hex.len() == 2 * KEY_LEN, "{}: a public key is {} hex digits", path.display(), 2 * KEY_LEN);
    for (byte, pair) in bytes.iter_mut().zip(hex.chunks_exact(2)) {
        let (Some(high), Some(low)) = (digit(pair[0]), digit(pair[1])) else {
            bail!("{}: a public key is hex digits", path.display());
        };
        *byte = high << 4 | low;
    }
    Ok(ReleaseKey::new(bytes))
}

/// Write `key` to `path` as PKCS#8 PEM, readable by its owner alone;
/// never over a file there, so that a key in use is not lost.
pub fn write_key(path: &Path, key: &SigningKey) -> Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let pem = key.to_pkcs8_pem(LineEnding::LF).context("encoding the key")?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("creating {} (a key there is never overwritten)", path.display()))?;
    file.write_all(pem.as_bytes()).with_context(|| format!("writing {}", path.display()))
}

/// The key at `path`.
pub fn read_key(path: &Path) -> Result<SigningKey> {
    let pem = fs::read_to_string(path).with_context(|| format!("reading the release key {}", path.display()))?;
    SigningKey::from_pkcs8_pem(&pem)
        .map_err(|e| anyhow::anyhow!("{}: not a P-256 key in PKCS#8 PEM: {e}", path.display()))
}

/// `bytes`, a coordinator's release (a binary image, as `rust-objcopy -O
/// binary` makes it), as sent and announced as `version`.
pub fn announced(bytes: &[u8], version: u16) -> Result<Announced> {
    let image = heatbus_modbus_cli::firmware_image(bytes)?;
    Ok(Announced::of(&image, version))
}

/// `key`'s signature of `bytes` as `version`. Refused where `key` is not
/// the one the firmware takes, `trusted`: a root would refuse the image.
pub fn sign(bytes: &[u8], version: u16, key: &SigningKey, trusted: &ReleaseKey) -> Result<Signed> {
    ensure!(
        public(key) == *trusted,
        "this key is not the one the firmware takes ({PUBLIC_KEY_FILE}): a root would refuse the image"
    );
    let image = announced(bytes, version)?;
    let signature: Signature = key.sign(&signature::message(&image));
    Ok(Signed { image, signature: signature.to_bytes().into() })
}

/// Check that `signed` is `trusted`'s signature of `bytes`.
pub fn verify(bytes: &[u8], signed: &Signed, trusted: &ReleaseKey) -> Result<()> {
    let image = announced(bytes, signed.image.version)?;
    if image.size != signed.image.size || image.sha256 != signed.image.sha256 {
        bail!("the signature file is of another image: size {} against {}", signed.image.size, image.size);
    }
    heatbus_tls::release::verify(trusted.bytes(), &signature::message(&signed.image), &signed.signature)
        .context("the signature")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An image of `len` bytes with an RP2350 `IMAGE_DEF` first.
    pub(crate) fn image(len: usize) -> Vec<u8> {
        let mut image: Vec<u8> = (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect();
        let block: [u32; 5] = [0xFFFF_DED3, 0x1021_0142, 0x0000_01FF, 0, 0xAB12_3579];
        for (i, w) in block.iter().enumerate() {
            image[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
        image
    }

    #[test]
    fn a_signed_image_verifies_and_another_does_not() {
        let key = new_key();
        let trusted = public(&key);
        let bytes = image(5001);
        let signed = sign(&bytes, 0x0063, &key, &trusted).unwrap();
        assert_eq!(signed.image.size, 5002, "the image as sent, padded to even");
        verify(&bytes, &signed, &trusted).unwrap();
        let read = Signed::parse(&signed.to_string()).unwrap();
        verify(&bytes, &read, &trusted).unwrap();

        let mut other = bytes.clone();
        other[4000] ^= 1;
        assert!(verify(&other, &signed, &trusted).is_err());
        let relabelled = Signed { image: Announced { version: 0x0064, ..signed.image }, ..signed };
        assert!(verify(&bytes, &relabelled, &trusted).is_err());
        assert!(verify(&bytes, &signed, &public(&new_key())).is_err());
    }

    #[test]
    fn only_the_key_the_firmware_takes_signs() {
        let key = new_key();
        let error = sign(&image(600), 1, &key, &public(&new_key())).unwrap_err();
        assert!(error.to_string().contains("not the one the firmware takes"));
    }

    #[test]
    fn a_key_is_written_for_its_owner_alone_and_never_over_another() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("heatbus-release-{}", std::process::id()));
        let path = dir.join("keys").join("release-key.pem");
        let key = new_key();
        write_key(&path, &key).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(public(&read_key(&path).unwrap()), public(&key));
        assert!(write_key(&path, &new_key()).is_err());
        assert_eq!(public(&read_key(&path).unwrap()), public(&key), "the first kept");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_public_key_reads_as_the_firmware_reads_it() {
        let trusted = public(&new_key());
        assert_eq!(ReleaseKey::from_hex(&public_hex(&trusted)), trusted);
    }

    #[test]
    fn what_modbus_cli_sends_is_the_signature_file_and_its_version() {
        let key = new_key();
        let bytes = image(600);
        let signed = sign(&bytes, 0x0102, &key, &public(&key)).unwrap();
        let text = signed.to_string();
        let sent = heatbus_modbus_cli::firmware_image(&bytes).unwrap();
        let release = heatbus_modbus_cli::release(&sent, Some(&text), None).unwrap();
        assert_eq!((release.version, release.signature), (0x0102, Some(signed.signature)));
        assert!(release.untrusted.is_some(), "a test key, not the firmware's");
        assert!(heatbus_modbus_cli::release(&sent, Some(&text), Some(0x0103)).is_err(), "another version");
        let mut other = bytes.clone();
        other[300] ^= 1;
        let other = heatbus_modbus_cli::firmware_image(&other).unwrap();
        assert!(heatbus_modbus_cli::release(&other, Some(&text), None).is_err(), "another image");
        let unsigned = heatbus_modbus_cli::release(&sent, None, Some(0x0102)).unwrap();
        assert_eq!(unsigned.signature, None);
        assert!(heatbus_modbus_cli::release(&sent, None, None).is_err(), "no version");
        assert_eq!(
            heatbus_modbus_cli::signature_path(Path::new("out/coordinator.bin")),
            Path::new("out/coordinator.bin.sig")
        );
    }
}
