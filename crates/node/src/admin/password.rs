//! The admin page's password (§4.9; proposals, 20.12.2026): kept only as
//! PBKDF2-HMAC-SHA-256 of it with a salt of its own ([`PasswordHash`]),
//! and the limit on wrong attempts ([`Attempts`]).
//!
//! The password is set over the bus (`admin_password`, as the Wi-Fi's
//! is), held in RAM until the network's core has hashed it, and never
//! stored as written: whoever reads the flash learns nothing of a password
//! the owner may use elsewhere. Once set, it is changed on the page too
//! (`POST /password`). Hashing takes [`ITERATIONS`] rounds, 0.59 s
//! on the RP2350 (bench, 20.12.2026), so it runs on core 1, never on the
//! bus's core; the rounds are stored with the hash, so a later release may
//! change them.

use super::hmac::{self, TAG_BYTES};

/// A password's bytes at least, and at most (the register's text).
pub const MIN_BYTES: usize = 8;
/// A password's bytes at most: the text at `admin_password`.
pub const MAX_BYTES: usize = 64;
/// The salt's bytes, from the TRNG.
pub const SALT_BYTES: usize = 16;
/// PBKDF2's rounds for a new hash.
pub const ITERATIONS: u32 = 10_000;
/// The most rounds a stored hash may ask for: what a login costs, bounded
/// whatever the flash holds.
const MAX_ITERATIONS: u32 = 1_000_000;
/// A hash's stored bytes: its rounds (u32, big-endian), the salt, the
/// key.
pub const STORED_BYTES: usize = 4 + SALT_BYTES + TAG_BYTES;

/// Whether `password` is one the page takes: [`MIN_BYTES`] to
/// [`MAX_BYTES`] bytes. A text in the register has no control characters
/// already.
pub const fn valid(password: &str) -> bool {
    password.len() >= MIN_BYTES && password.len() <= MAX_BYTES
}

/// What is kept of the password: PBKDF2 of it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PasswordHash {
    iterations: u32,
    salt: [u8; SALT_BYTES],
    key: [u8; TAG_BYTES],
}

impl core::fmt::Debug for PasswordHash {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PasswordHash").field("iterations", &self.iterations).finish_non_exhaustive()
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for PasswordHash {
    fn format(&self, f: defmt::Formatter<'_>) {
        defmt::write!(f, "PasswordHash {{ iterations: {=u32}, .. }}", self.iterations);
    }
}

impl PasswordHash {
    /// The hash of `password` with `salt`, in `iterations` rounds (at least
    /// 1).
    pub fn new(password: &[u8], salt: [u8; SALT_BYTES], iterations: u32) -> PasswordHash {
        let iterations = iterations.max(1);
        PasswordHash { iterations, salt, key: hmac::pbkdf2(password, &salt, iterations) }
    }

    /// Whether `password` is the one hashed.
    pub fn verify(&self, password: &[u8]) -> bool {
        hmac::equal(&hmac::pbkdf2(password, &self.salt, self.iterations), &self.key)
    }

    /// What is stored.
    pub fn to_bytes(&self) -> [u8; STORED_BYTES] {
        let mut out = [0; STORED_BYTES];
        out[..4].copy_from_slice(&self.iterations.to_be_bytes());
        out[4..4 + SALT_BYTES].copy_from_slice(&self.salt);
        out[4 + SALT_BYTES..].copy_from_slice(&self.key);
        out
    }

    /// The hash stored as `bytes`, if they are one: [`STORED_BYTES`] long,
    /// with 1 to `MAX_ITERATIONS` rounds.
    pub fn from_bytes(bytes: &[u8]) -> Option<PasswordHash> {
        let bytes: &[u8; STORED_BYTES] = bytes.try_into().ok()?;
        let (iterations, rest) = bytes.split_first_chunk::<4>()?;
        let (salt, key) = rest.split_first_chunk::<SALT_BYTES>()?;
        let iterations = u32::from_be_bytes(*iterations);
        (1..=MAX_ITERATIONS).contains(&iterations).then_some(())?;
        Some(PasswordHash { iterations, salt: *salt, key: key.try_into().ok()? })
    }
}

/// Wrong passwords taken in a row before each further one costs a wait.
pub const FREE_ATTEMPTS: u32 = 5;
/// The wait after the first wrong password past [`FREE_ATTEMPTS`], in ms;
/// each further one doubles it.
pub const FIRST_WAIT_MS: u64 = 30_000;
/// The longest wait, in ms.
pub const MAX_WAIT_MS: u64 = 15 * 60_000;
/// Wrong passwords are forgotten after this long without one, in ms.
pub const FORGET_MS: u64 = 24 * 3_600_000;

/// The limit on wrong passwords (a proposal, 20.12.2026): [`FREE_ATTEMPTS`]
/// in a row are free, then each costs a wait before the next is even
/// checked, from [`FIRST_WAIT_MS`] doubling to [`MAX_WAIT_MS`]. One limit
/// for every client, not one an address: the page is on a LAN, where an
/// address costs nothing to change. Whoever keeps guessing can keep the
/// owner waiting too, never longer than [`MAX_WAIT_MS`] at a time; heating
/// and the bus are not touched, and a restart of the root ends it. Kept in
/// RAM only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Attempts {
    /// Wrong passwords in a row.
    failures: u32,
    /// When the last was, in ms on the caller's clock.
    last_ms: u64,
}

impl Attempts {
    /// No wrong password yet.
    pub const NEW: Attempts = Attempts { failures: 0, last_ms: 0 };

    /// How long, in ms, before a password may be tried at `now_ms`; `None`
    /// where one may be now.
    pub fn wait_ms(&self, now_ms: u64) -> Option<u64> {
        let until = self.last_ms.saturating_add(wait_after(self.failures));
        (until > now_ms).then(|| until - now_ms)
    }

    /// A wrong password at `now_ms`.
    pub const fn failed(&mut self, now_ms: u64) {
        if now_ms.saturating_sub(self.last_ms) >= FORGET_MS {
            self.failures = 0;
        }
        self.failures = self.failures.saturating_add(1);
        self.last_ms = now_ms;
    }

    /// The right password: the wrong ones before it are forgotten.
    pub const fn succeeded(&mut self) {
        *self = Attempts::NEW;
    }
}

/// The wait after the `n`th wrong password in a row, in ms.
const fn wait_after(n: u32) -> u64 {
    match n.checked_sub(FREE_ATTEMPTS) {
        None => 0,
        // Past 2^5 the wait is above the longest anyway.
        Some(extra) if extra >= 6 => MAX_WAIT_MS,
        Some(extra) => {
            let wait = FIRST_WAIT_MS << extra;
            if wait < MAX_WAIT_MS { wait } else { MAX_WAIT_MS }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_takes_its_own_password_only() {
        let hash = PasswordHash::new(b"correct horse", [7; SALT_BYTES], 10);
        assert!(hash.verify(b"correct horse"));
        assert!(!hash.verify(b"correct horsf"));
        assert!(!hash.verify(b""));
        assert_ne!(hash, PasswordHash::new(b"correct horse", [8; SALT_BYTES], 10), "the salt counts");
    }

    #[test]
    fn a_hash_is_stored_and_read_back() {
        let hash = PasswordHash::new(b"correct horse", [7; SALT_BYTES], 10);
        assert_eq!(PasswordHash::from_bytes(&hash.to_bytes()), Some(hash));
        assert_eq!(PasswordHash::from_bytes(&hash.to_bytes()[1..]), None);
        let mut bytes = hash.to_bytes();
        bytes[..4].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(PasswordHash::from_bytes(&bytes), None, "no rounds");
        bytes[..4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(PasswordHash::from_bytes(&bytes), None, "a login that would never end");
    }

    #[test]
    fn neither_debug_nor_the_log_shows_the_hash() {
        let hash = PasswordHash::new(b"correct horse", [7; SALT_BYTES], 10);
        assert_eq!(format!("{hash:?}"), "PasswordHash { iterations: 10, .. }");
    }

    #[test]
    fn a_password_has_8_to_64_bytes() {
        assert!(!valid("short"));
        assert!(valid("12345678"));
        assert!(valid(&"x".repeat(64)));
        assert!(!valid(&"x".repeat(65)));
        assert!(valid("zażółćgę"), "UTF-8 counts in bytes");
    }

    #[test]
    fn five_wrong_passwords_are_free_then_each_waits_longer() {
        let mut a = Attempts::NEW;
        let mut now = 1_000;
        for _ in 0..FREE_ATTEMPTS - 1 {
            a.failed(now);
            assert_eq!(a.wait_ms(now), None);
            now += 1;
        }
        a.failed(now);
        assert_eq!(a.wait_ms(now), Some(FIRST_WAIT_MS), "the fifth");
        assert_eq!(a.wait_ms(now + FIRST_WAIT_MS - 1), Some(1));
        assert_eq!(a.wait_ms(now + FIRST_WAIT_MS), None);
        now += FIRST_WAIT_MS;
        a.failed(now);
        assert_eq!(a.wait_ms(now), Some(2 * FIRST_WAIT_MS));
        for _ in 0..40 {
            now += MAX_WAIT_MS;
            a.failed(now);
        }
        assert_eq!(a.wait_ms(now), Some(MAX_WAIT_MS), "bounded");
    }

    #[test]
    fn the_right_password_or_a_quiet_day_forgets_the_wrong_ones() {
        let mut a = Attempts::NEW;
        for t in 0..10 {
            a.failed(t);
        }
        a.succeeded();
        assert_eq!(a, Attempts::NEW);
        for t in 0..10 {
            a.failed(t);
        }
        a.failed(10 + FORGET_MS);
        assert_eq!(a.wait_ms(10 + FORGET_MS), None, "one wrong password, a day after the last");
    }
}
