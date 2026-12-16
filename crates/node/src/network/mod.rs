//! The root's network (§4.9; §12.8 region 2; a proposal, 16.12.2026):
//! whether this coordinator is the root, the Wi-Fi network it joins and the
//! NTP server it takes the time from, as its parent or the tool sets them;
//! and what the firmware reports of them ([`Status`]).
//!
//! Only the root joins a network (§4.9: the LAN is off while a coordinator
//! is not the root), so none of this travels down the tree. The settings
//! are served on the coordinator's network page (0x0900–0x09FF): `root`, a
//! register; the network's name, its password and the NTP server, texts
//! ([`Text`]) at [`SSID`], [`PASSWORD`] and [`NTP_SERVER`]. The password is
//! write-only: it reads 0, and `network_set` shows whether one is set.
//!
//! The firmware reads [`Network::wifi`] to know what to join, and reports
//! where it stands with [`Status`].

use heatbus_protocol::pdu::Exception;
use heatbus_registers::bits::network_set;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{NtpSource, WifiState};
use heatbus_registers::na;
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use crate::stored::{self, OWN, Set};

pub mod dhcp;
use crate::text::Text;

/// The bytes of a Wi-Fi network's name (802.11: at most 32).
pub const SSID_BYTES: usize = 32;
/// The bytes of its password: a passphrase of up to 63 characters, or a
/// key of 64 hex digits.
pub const PASSWORD_BYTES: usize = 64;
/// The bytes of the NTP server's host name.
pub const NTP_BYTES: usize = 64;
/// The NTP server where none is set.
pub const DEFAULT_NTP_SERVER: &str = "pool.ntp.org";

/// Where the network's name starts.
pub const SSID: u16 = co::RANGE_NETWORK.first + 0x10;
/// Where its password starts.
pub const PASSWORD: u16 = SSID + words(SSID_BYTES);
/// Where the NTP server's name starts.
pub const NTP_SERVER: u16 = PASSWORD + words(PASSWORD_BYTES);

/// The registers `bytes` of text take.
#[expect(clippy::cast_possible_truncation, reason = "a text of at most 64 bytes")]
const fn words(bytes: usize) -> u16 {
    (bytes / 2) as u16
}

const _: () = assert!(
    co::NTP_AGE.addr < SSID && NTP_SERVER + words(NTP_BYTES) <= co::RANGE_NETWORK.first + 0x60,
    "the texts lie past the network's registers, before what is reserved for MQTT"
);

/// The texts on the network page: where each starts, and its length in
/// registers.
const TEXTS: [(u16, u16); 3] =
    [(SSID, words(SSID_BYTES)), (PASSWORD, words(PASSWORD_BYTES)), (NTP_SERVER, words(NTP_BYTES))];

/// The root's network settings. Its `Debug` and `defmt::Format` never show
/// the password, only whether there is one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Network {
    /// Whether this coordinator is the root.
    pub root: bool,
    /// The Wi-Fi network's name; none leaves the Wi-Fi off.
    pub ssid: Text<SSID_BYTES>,
    /// Its password: none for an open network. Never read over the bus.
    password: Text<PASSWORD_BYTES>,
    /// The NTP server's host name; none is [`DEFAULT_NTP_SERVER`].
    pub ntp_server: Text<NTP_BYTES>,
    /// Which were set, as `network_set`'s bits.
    pub set: Set,
}

impl core::fmt::Debug for Network {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Network")
            .field("root", &self.root)
            .field("ssid", &self.ssid.as_str())
            .field("password", &if self.password.is_empty() { "none" } else { "set" })
            .field("ntp_server", &self.ntp_server.as_str())
            .field("set", &self.set)
            .finish()
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for Network {
    fn format(&self, f: defmt::Formatter<'_>) {
        defmt::write!(
            f,
            "root {=bool}, Wi-Fi {=str} (password {=str}), NTP {=str}",
            self.root,
            self.ssid.as_str(),
            if self.password.is_empty() { "none" } else { "set" },
            self.ntp_server()
        );
    }
}

/// What to join. Its `Debug` and `defmt::Format` never show the password.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Wifi<'a> {
    /// The network's name.
    pub ssid: &'a str,
    /// Its password, empty for an open network.
    pub password: &'a str,
}

impl core::fmt::Debug for Wifi<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Wifi").field("ssid", &self.ssid).finish_non_exhaustive()
    }
}

impl Network {
    /// Not the root, no network, the default NTP server; nothing set.
    pub const DEFAULT: Network =
        Network { root: false, ssid: Text::EMPTY, password: Text::EMPTY, ntp_server: Text::EMPTY, set: Set::NONE };

    /// The network to join: only the root's, and only one with a name.
    pub fn wifi(&self) -> Option<Wifi<'_>> {
        (self.root && !self.ssid.is_empty())
            .then(|| Wifi { ssid: self.ssid.as_str(), password: self.password.as_str() })
    }

    /// The NTP server to ask where neither the setting nor the DHCP
    /// server names one: the setting, or [`DEFAULT_NTP_SERVER`].
    pub fn ntp_server(&self) -> &str {
        self.ntp_setting().unwrap_or(DEFAULT_NTP_SERVER)
    }

    /// The NTP server the `ntp` setting names, which comes before the one
    /// the DHCP server advertises ([`dhcp`]).
    pub fn ntp_setting(&self) -> Option<&str> {
        (!self.ntp_server.is_empty()).then(|| self.ntp_server.as_str())
    }

    /// Register `addr` of the settings on the network page: `root`,
    /// `network_set` and the texts, the password reading 0; `None`
    /// elsewhere.
    pub fn word(&self, addr: u16) -> Option<u16> {
        match addr {
            a if a == co::ROOT.addr => Some(u16::from(self.root)),
            a if a == co::NETWORK_SET.addr => Some(u16::try_from(self.set.bits()).unwrap_or(u16::MAX)),
            a if text(a).is_some_and(|(start, _)| start == PASSWORD) => Some(0),
            a if text(a).is_some_and(|(start, _)| start == SSID) => Some(self.ssid.word(usize::from(a - SSID))),
            a if text(a).is_some_and(|(start, _)| start == NTP_SERVER) => {
                Some(self.ntp_server.word(usize::from(a - NTP_SERVER)))
            }
            _ => None,
        }
    }

    /// With `root` written as `bits`: 0 or 1 sets it, its "not available"
    /// resets it. The value is in the register's range, as the request
    /// checked.
    #[must_use]
    pub fn with_root(self, bits: u32) -> Network {
        let bit = bit(network_set::ROOT);
        if bits == u32::from(na::U16) {
            Network { root: false, set: self.set.without(bit), ..self }
        } else {
            Network { root: bits != 0, set: self.set.union(bit), ..self }
        }
    }

    /// With `values` written from `start`, if `start` lies in a text: the
    /// write must lie within it (else 02) and leave it valid (else 03);
    /// all 0 resets it. `None` for a write elsewhere.
    pub fn written(&self, start: u16, values: &[u16]) -> Option<Result<Network, Exception>> {
        let (first, len) = text(start)?;
        let n = usize::from(start - first);
        if n + values.len() > usize::from(len) {
            return Some(Err(Exception::IllegalDataAddress));
        }
        let mut network = *self;
        let ok = match first {
            f if f == SSID => written(&mut network.ssid, n, values),
            f if f == PASSWORD => {
                written(&mut network.password, n, values) && valid_password(network.password.as_str())
            }
            _ => written(&mut network.ntp_server, n, values),
        };
        if !ok {
            return Some(Err(Exception::IllegalDataValue));
        }
        let (bit, empty) = match first {
            f if f == SSID => (network_set::WIFI_SSID, network.ssid.is_empty()),
            f if f == PASSWORD => (network_set::WIFI_PASSWORD, network.password.is_empty()),
            _ => (network_set::NTP_SERVER, network.ntp_server.is_empty()),
        };
        network.set = if empty { network.set.without(self::bit(bit)) } else { network.set.union(self::bit(bit)) };
        Some(Ok(network))
    }
}

/// The text `addr` lies in: where it starts, and its length.
fn text(addr: u16) -> Option<(u16, u16)> {
    TEXTS.into_iter().find(|&(start, len)| (start..start + len).contains(&addr))
}

/// Write `values` into `text` from its register `n`; whether that left a
/// valid text.
fn written<const N: usize>(text: &mut Text<N>, n: usize, values: &[u16]) -> bool {
    text.written(n, values).map(|t| *text = t).is_some()
}

/// A `network_set` bit as a [`Set`].
const fn bit(mask: u16) -> Set {
    Set::from_bits(mask as u32)
}

/// Whether `password` is one the Wi-Fi takes: none (an open network), a
/// passphrase of 8 to 63 printable ASCII characters, or a key of 64 hex
/// digits.
fn valid_password(password: &str) -> bool {
    match password.len() {
        0 => true,
        8..=63 => password.bytes().all(|b| (0x20..=0x7E).contains(&b)),
        64 => password.bytes().all(|b| b.is_ascii_hexdigit()),
        _ => false,
    }
}

impl Settings for Network {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        if self.set.union(bit(network_set::ROOT)) == self.set {
            stored::put_register(w, OWN, &co::ROOT, u32::from(self.root))?;
        }
        let texts: [(u16, &[u8]); 3] = [
            (stored::WIFI_SSID, self.ssid.bytes()),
            (stored::WIFI_PASSWORD, self.password.bytes()),
            (stored::NTP_SERVER, self.ntp_server.bytes()),
        ];
        // Only a text with something in it is set.
        texts.into_iter().filter(|(_, bytes)| bytes[0] != 0).try_for_each(|(tag, bytes)| w.put(tag, bytes))
    }

    fn from_payload(payload: &[u8]) -> Network {
        let Some(entries) = read(payload).entries() else { return Network::DEFAULT };
        let mut network = Network::DEFAULT;
        if let Some(bits) = stored::register(entries, OWN, &co::ROOT) {
            network = network.with_root(bits);
        }
        if let Some(ssid) = entries.get(stored::WIFI_SSID).and_then(Text::from_bytes).filter(|t| !t.is_empty()) {
            network.ssid = ssid;
            network.set = network.set.union(bit(network_set::WIFI_SSID));
        }
        if let Some(password) = entries
            .get(stored::WIFI_PASSWORD)
            .and_then(Text::from_bytes)
            .filter(|t| !t.is_empty() && valid_password(t.as_str()))
        {
            network.password = password;
            network.set = network.set.union(bit(network_set::WIFI_PASSWORD));
        }
        if let Some(ntp) = entries.get(stored::NTP_SERVER).and_then(Text::from_bytes).filter(|t| !t.is_empty()) {
            network.ntp_server = ntp;
            network.set = network.set.union(bit(network_set::NTP_SERVER));
        }
        network
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        let root = stored::takes(OWN, &[&co::ROOT], tag, value) && value != na::U16.to_be_bytes();
        let ssid = tag == stored::WIFI_SSID && Text::<SSID_BYTES>::from_bytes(value).is_some_and(|t| !t.is_empty());
        let password = tag == stored::WIFI_PASSWORD
            && Text::<PASSWORD_BYTES>::from_bytes(value).is_some_and(|t| !t.is_empty() && valid_password(t.as_str()));
        let ntp = tag == stored::NTP_SERVER && Text::<NTP_BYTES>::from_bytes(value).is_some_and(|t| !t.is_empty());
        root || ssid || password || ntp
    }
}

/// Where the network stands, as the firmware reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Status {
    /// Where the Wi-Fi stands.
    pub wifi: WifiState,
    /// The access point's signal while online, in dBm.
    pub rssi_dbm: Option<i16>,
    /// The address the network's DHCP server gave.
    pub address: Option<[u8; 4]>,
    /// When the clock was last set from NTP, in ms on the caller's clock.
    pub ntp_synced_ms: Option<u64>,
    /// The NTP server last asked: where it came from, and its address.
    pub ntp_server: Option<(NtpSource, [u8; 4])>,
}

impl Status {
    /// Off: nothing joined, nothing synced.
    pub const OFF: Status =
        Status { wifi: WifiState::Off, rssi_dbm: None, address: None, ntp_synced_ms: None, ntp_server: None };

    /// Register `addr` of the status on the network page, at `now_ms`;
    /// `None` elsewhere.
    pub fn word(&self, addr: u16, now_ms: u64) -> Option<u16> {
        let [o1, o2, o3, o4] = self.address.unwrap_or_default();
        let (source, [n1, n2, n3, n4]) = self.ntp_server.unwrap_or((NtpSource::None, [0; 4]));
        match addr {
            a if a == co::NTP_SOURCE.addr => Some(source.raw()),
            a if a == co::NTP_ADDRESS.addr => Some(u16::from_be_bytes([n1, n2])),
            a if a == co::NTP_ADDRESS.addr + 1 => Some(u16::from_be_bytes([n3, n4])),
            a if a == co::WIFI_STATE.addr => Some(self.wifi.raw()),
            a if a == co::WIFI_RSSI.addr => Some(self.rssi_dbm.unwrap_or(na::I16).cast_unsigned()),
            a if a == co::IP_ADDRESS.addr => Some(u16::from_be_bytes([o1, o2])),
            a if a == co::IP_ADDRESS.addr + 1 => Some(u16::from_be_bytes([o3, o4])),
            a if a == co::NTP_AGE.addr => Some(self.ntp_synced_ms.map_or(na::U16, |at| {
                u16::try_from(now_ms.saturating_sub(at) / 1000).unwrap_or(u16::MAX).min(na::U16 - 1)
            })),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str, len: usize) -> Vec<u16> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.resize(2 * len, 0);
        bytes.chunks(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect()
    }

    fn write(network: Network, start: u16, text: &str, len: usize) -> Result<Network, Exception> {
        network.written(start, &words(text, len)).unwrap()
    }

    #[test]
    fn only_the_root_with_a_network_named_joins_it() {
        let mut n = Network::DEFAULT;
        assert_eq!(n.wifi(), None);
        n = write(n, SSID, "home", 16).unwrap();
        assert_eq!(n.wifi(), None, "not the root");
        n = n.with_root(1);
        assert_eq!(n.wifi(), Some(Wifi { ssid: "home", password: "" }), "an open network");
        n = write(n, PASSWORD, "correct horse", 32).unwrap();
        assert_eq!(n.wifi().unwrap().password, "correct horse");
        assert_eq!(n.ntp_server(), DEFAULT_NTP_SERVER);
        n = write(n, NTP_SERVER, "ntp.example", 32).unwrap();
        assert_eq!(n.ntp_server(), "ntp.example");
        assert_eq!(n.with_root(0).wifi(), None);
    }

    #[test]
    fn the_password_is_write_only_and_must_be_one_the_wifi_takes() {
        let n = write(Network::DEFAULT, PASSWORD, "correct horse", 32).unwrap();
        assert!((PASSWORD..PASSWORD + 32).all(|a| n.word(a) == Some(0)), "it reads 0");
        assert_eq!(n.word(co::NETWORK_SET.addr), Some(network_set::WIFI_PASSWORD), "set shows");
        assert_eq!(write(n, PASSWORD, "short", 32), Err(Exception::IllegalDataValue), "under 8");
        assert_eq!(write(n, PASSWORD, &"a".repeat(64), 32), Ok(write(n, PASSWORD, &"a".repeat(64), 32).unwrap()));
        assert_eq!(write(n, PASSWORD, &"g".repeat(64), 32), Err(Exception::IllegalDataValue), "64, not hex");
        let cleared = write(n, PASSWORD, "", 32).unwrap();
        assert_eq!(cleared.word(co::NETWORK_SET.addr), Some(0), "all 0 resets it");
    }

    #[test]
    fn a_text_write_lies_within_one_text() {
        let n = Network::DEFAULT;
        assert_eq!(n.written(SSID + 15, &[0, 0]), Some(Err(Exception::IllegalDataAddress)), "into the password");
        assert_eq!(n.written(co::ROOT.addr, &[1]), None, "not a text");
        let n = write(n, SSID, "Dom", 16).unwrap();
        assert_eq!(n.word(SSID), Some(u16::from_be_bytes(*b"Do")));
        assert_eq!(n.word(SSID + 1), Some(u16::from_be_bytes(*b"m\0")));
        assert_eq!(n.written(SSID, &[0x0100]), Some(Err(Exception::IllegalDataValue)), "a 0 byte inside");
    }

    #[test]
    fn what_was_set_is_stored_and_read_back_the_rest_at_its_default() {
        let n = write(Network::DEFAULT.with_root(1), SSID, "home", 16).unwrap();
        let n = write(n, PASSWORD, "correct horse", 32).unwrap();
        let mut buf = [0; 512];
        let mut w = Writer::new(&mut buf).unwrap();
        n.encode(&mut w).unwrap();
        let payload = w.finish();
        assert_eq!(Network::from_payload(payload), n);
        let entries = read(payload).entries().unwrap();
        assert!(entries.get(stored::NTP_SERVER).is_none(), "unset, not stored");
        for e in entries {
            assert!(Network::takes(e.tag, e.value), "it takes what it wrote: 0x{:04X}", e.tag);
        }
        let mut short = [0; PASSWORD_BYTES];
        short[..5].copy_from_slice(b"short");
        assert!(!Network::takes(stored::WIFI_PASSWORD, &short), "a password the Wi-Fi would not take");
        assert!(!Network::takes(stored::WIFI_SSID, &[0; SSID_BYTES]), "an empty text is no entry");
        assert!(!Network::takes(co::ROOT.addr, &na::U16.to_be_bytes()), "a reset is no entry");
        assert_eq!(Network::from_payload(&[]), Network::DEFAULT);
    }

    #[test]
    fn the_password_never_shows_in_debug_output() {
        let n = write(Network::DEFAULT.with_root(1), PASSWORD, "correct horse", 32).unwrap();
        let shown = format!("{n:?} {:?}", n.wifi());
        assert!(!shown.contains("correct"), "{shown}");
        assert!(shown.contains("password: \"set\""), "{shown}");
    }

    #[test]
    fn the_status_reads_as_its_registers() {
        let s = Status {
            wifi: WifiState::Online,
            rssi_dbm: Some(-61),
            address: Some([192, 168, 1, 20]),
            ntp_synced_ms: Some(1_000),
            ntp_server: Some((NtpSource::Setting, [192, 168, 1, 2])),
        };
        assert_eq!(s.word(co::NTP_SOURCE.addr, 0), Some(NtpSource::Setting.raw()));
        assert_eq!(s.word(co::NTP_ADDRESS.addr + 1, 0), Some(0x0102));
        assert_eq!(Status::OFF.word(co::NTP_SOURCE.addr, 0), Some(NtpSource::None.raw()));
        assert_eq!(s.word(co::WIFI_STATE.addr, 0), Some(WifiState::Online.raw()));
        assert_eq!(s.word(co::WIFI_RSSI.addr, 0), Some((-61i16).cast_unsigned()));
        assert_eq!(s.word(co::IP_ADDRESS.addr, 0), Some(0xC0A8));
        assert_eq!(s.word(co::IP_ADDRESS.addr + 1, 0), Some(0x0114));
        assert_eq!(s.word(co::NTP_AGE.addr, 61_500), Some(60));
        assert_eq!(Status::OFF.word(co::NTP_AGE.addr, 0), Some(na::U16));
        assert_eq!(Status::OFF.word(co::WIFI_RSSI.addr, 0), Some(na::I16.cast_unsigned()));
    }
}
