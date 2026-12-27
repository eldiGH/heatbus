//! The root's network (§4.9; §12.8 region 2; a proposal, 16.12.2026):
//! whether this coordinator is the root, the Wi-Fi network it joins, the
//! NTP server it takes the time from and the MQTT broker it publishes to
//! (§13), as its parent or the tool sets them; and what the firmware
//! reports of them ([`Status`]).
//!
//! Only the root joins a network (§4.9: the LAN is off while a coordinator
//! is not the root), so none of this travels down the tree. The settings
//! are served on the coordinator's network page (0x0900–0x09FF): `root`, a
//! register; the network's name, its password and the NTP server, texts
//! ([`Text`]) at [`SSID`], [`PASSWORD`] and [`NTP_SERVER`]; `mqtt_port`
//! `mqtt_tls`, `mqtt_tls_insecure` and `mqtt_no_commands`, and the broker's host, its user,
//! password and the topics' prefix, texts at [`MQTT_HOST`] to
//! [`MQTT_PREFIX`]; the owner's root certificate for the broker on a page
//! of its own ([`ca`]). The passwords are write-only: they
//! read 0, and `network_set` shows whether one is set.
//!
//! The admin page's settings are on a page of their own (0x0C00–0x0CFF),
//! stored with the network's: the origins that may frame the page, a text
//! at [`ADMIN_FRAME`], and the key of the HTTPS server's certificate, which
//! the firmware makes once and sets with [`Network::with_https_key`]; it is
//! never read over the bus, and `https_renew` drops it. The page's
//! password is a write-only text at [`ADMIN_PASSWORD`], held here only
//! until the firmware has hashed it ([`Network::admin_password_pending`],
//! [`Network::with_admin_hash`]), which is what is stored; the key that
//! signs its sessions is the firmware's to make, as the HTTPS key is
//! ([`Network::with_session_key`]), and `admin_logout` or a new password
//! drops it.
//!
//! The firmware asks `Coordinator::wifi` what to join, [`Network::wifi`]
//! but during a [`trial`] of another network, and reports where it stands
//! with [`Status`].

use heatbus_protocol::pdu::Exception;
use heatbus_registers::bits::network_set;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{HttpsState, MqttState, NtpSource, WifiState};
use heatbus_registers::{Reg, na};
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use crate::admin::certificate::Served;
use crate::admin::password::{self, PasswordHash};
use crate::admin::session;
use crate::stored::{self, OWN, Set};

pub mod ca;
pub mod dhcp;
pub mod nearby;
pub mod starts;
pub mod trial;
use crate::text::Text;
use ca::{Ca, MQTT_CA};

/// The bytes of a Wi-Fi network's name (802.11: at most 32).
pub const SSID_BYTES: usize = 32;
/// The bytes of its password: a passphrase of up to 63 characters, or a
/// key of 64 hex digits.
pub const PASSWORD_BYTES: usize = 64;
/// The bytes of the NTP server's host name.
pub const NTP_BYTES: usize = 64;
/// The NTP server where none is set.
pub const DEFAULT_NTP_SERVER: &str = "pool.ntp.org";
/// The bytes of the MQTT broker's host, its user, and its password.
pub const MQTT_BYTES: usize = 64;
/// The bytes of the MQTT topics' prefix.
pub const PREFIX_BYTES: usize = 32;
/// The bytes of the origins that may frame the admin page.
pub const FRAME_BYTES: usize = 128;
/// Who may frame the admin page where nothing is set: the page itself.
pub const DEFAULT_FRAME: &str = "'self'";
/// The bytes of the HTTPS server's key: a P-256 scalar.
pub const KEY_BYTES: usize = 32;
/// The MQTT broker's port where none is set: MQTT's own.
pub const DEFAULT_MQTT_PORT: u16 = 1883;
/// The MQTT broker's port where none is set, over TLS: MQTT's own.
pub const DEFAULT_MQTT_TLS_PORT: u16 = 8883;
/// The topics' prefix where none is set (owner, 16.12.2026).
pub const DEFAULT_PREFIX: &str = "heatbus";

/// Where the network's name starts.
pub const SSID: u16 = co::RANGE_NETWORK.first + 0x10;
/// Where its password starts.
pub const PASSWORD: u16 = SSID + words(SSID_BYTES);
/// Where the NTP server's name starts.
pub const NTP_SERVER: u16 = PASSWORD + words(PASSWORD_BYTES);
/// Where the MQTT broker's host starts.
pub const MQTT_HOST: u16 = co::RANGE_NETWORK.first + 0x70;
/// Where the MQTT user starts.
pub const MQTT_USER: u16 = MQTT_HOST + words(MQTT_BYTES);
/// Where the MQTT password starts.
pub const MQTT_PASSWORD: u16 = MQTT_USER + words(MQTT_BYTES);
/// Where the MQTT topics' prefix starts.
pub const MQTT_PREFIX: u16 = MQTT_PASSWORD + words(MQTT_BYTES);
/// Where the certificate's fingerprint starts: 16 registers.
pub const FINGERPRINT: u16 = co::RANGE_ADMIN.first + 0x10;
/// Where the origins that may frame the admin page start.
pub const ADMIN_FRAME: u16 = co::RANGE_ADMIN.first + 0x20;
/// Where the admin page's password starts.
pub const ADMIN_PASSWORD: u16 = co::RANGE_ADMIN.first + 0x60;

/// The registers `bytes` of text take.
#[expect(clippy::cast_possible_truncation, reason = "a text of at most 128 bytes")]
const fn words(bytes: usize) -> u16 {
    (bytes / 2) as u16
}

const _: () = assert!(
    co::NTP_AGE.addr < SSID
        && NTP_SERVER + words(NTP_BYTES) <= co::MQTT_STATE.addr
        && co::MQTT_PORT.addr < MQTT_HOST
        && co::MQTT_TLS.addr < MQTT_HOST
        && MQTT_PREFIX + words(PREFIX_BYTES) <= co::RANGE_NETWORK.last + 1
        && co::HTTPS_RENEW.addr < FINGERPRINT
        && FINGERPRINT + 16 <= ADMIN_FRAME
        && ADMIN_FRAME + words(FRAME_BYTES) <= ADMIN_PASSWORD
        && ADMIN_PASSWORD + words(password::MAX_BYTES) <= co::RANGE_ADMIN.last + 1,
    "the texts lie past the registers of their part of the page, within it"
);

/// The texts on the network page: where each starts, its length in
/// registers, and its bit in `network_set`.
const TEXTS: [(u16, u16, u16); 9] = [
    (SSID, words(SSID_BYTES), network_set::WIFI_SSID),
    (PASSWORD, words(PASSWORD_BYTES), network_set::WIFI_PASSWORD),
    (NTP_SERVER, words(NTP_BYTES), network_set::NTP_SERVER),
    (MQTT_HOST, words(MQTT_BYTES), network_set::MQTT_HOST),
    (MQTT_USER, words(MQTT_BYTES), network_set::MQTT_USER),
    (MQTT_PASSWORD, words(MQTT_BYTES), network_set::MQTT_PASSWORD),
    (MQTT_PREFIX, words(PREFIX_BYTES), network_set::MQTT_PREFIX),
    (ADMIN_FRAME, words(FRAME_BYTES), network_set::ADMIN_FRAME),
    (ADMIN_PASSWORD, words(password::MAX_BYTES), network_set::ADMIN_PASSWORD),
];

/// The root's network settings. Its `Debug` and `defmt::Format` never show
/// the password, only whether there is one.
#[derive(Clone, Copy, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "each is a setting of its own, with its register")]
pub struct Network {
    /// Whether this coordinator is the root.
    pub root: bool,
    /// The Wi-Fi network's name; none leaves the Wi-Fi off.
    pub ssid: Text<SSID_BYTES>,
    /// Its password: none for an open network. Never read over the bus.
    password: Text<PASSWORD_BYTES>,
    /// The NTP server's host name; none is [`DEFAULT_NTP_SERVER`].
    pub ntp_server: Text<NTP_BYTES>,
    /// The MQTT broker's host name or IPv4 address; none leaves MQTT off.
    pub mqtt_host: Text<MQTT_BYTES>,
    /// The broker's port; 0 is [`DEFAULT_MQTT_PORT`], or
    /// [`DEFAULT_MQTT_TLS_PORT`] over TLS.
    pub mqtt_port: u16,
    /// Whether the broker is spoken to over TLS.
    pub mqtt_tls: bool,
    /// Whether, over TLS, any broker is taken, its certificate unchecked.
    pub mqtt_tls_insecure: bool,
    /// Whether no command is taken over MQTT: the root only publishes.
    pub mqtt_no_commands: bool,
    /// The owner's root certificate for the broker; none trusts only the
    /// firmware's.
    pub mqtt_ca: Ca,
    /// The MQTT user; none connects without one.
    pub mqtt_user: Text<MQTT_BYTES>,
    /// The MQTT password. Never read over the bus.
    mqtt_password: Text<MQTT_BYTES>,
    /// The topics' prefix; none is [`DEFAULT_PREFIX`].
    pub mqtt_prefix: Text<PREFIX_BYTES>,
    /// The origins that may frame the admin page; none is [`DEFAULT_FRAME`].
    pub admin_frame: Text<FRAME_BYTES>,
    /// The HTTPS server's key, once the firmware made one. Never read over
    /// the bus.
    https_key: Option<[u8; KEY_BYTES]>,
    /// The admin page's password as written, until the firmware has hashed
    /// it: never stored, never read over the bus.
    admin_password: Text<{ password::MAX_BYTES }>,
    /// The admin page's password, hashed. Never read over the bus.
    admin_hash: Option<PasswordHash>,
    /// The key that signs the admin page's sessions, once the firmware made
    /// one. Never read over the bus.
    session_key: Option<[u8; session::KEY_BYTES]>,
    /// Which were set, as `network_set`'s bits.
    pub set: Set,
}

/// The MQTT broker to publish to. Its `Debug` never shows the password.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Mqtt<'a> {
    /// Its host name or IPv4 address.
    pub host: &'a str,
    /// Its TCP port.
    pub port: u16,
    /// Whether over TLS, the broker's certificate checked for `host`
    /// unless `insecure`.
    pub tls: bool,
    /// Whether, over TLS, any broker is taken, its certificate unchecked.
    pub insecure: bool,
    /// Whether commands are taken from it.
    pub commands: bool,
    /// The owner's root certificate, trusted beside the firmware's (DER).
    pub ca: Option<&'a [u8]>,
    /// The user, empty for none.
    pub user: &'a str,
    /// The password, empty for none.
    pub password: &'a str,
    /// The topics' prefix.
    pub prefix: &'a str,
}

impl core::fmt::Debug for Mqtt<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Mqtt")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("insecure", &self.insecure)
            .field("commands", &self.commands)
            .field("ca", &self.ca.map(<[u8]>::len))
            .field("user", &self.user)
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

impl core::fmt::Debug for Network {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Network")
            .field("root", &self.root)
            .field("ssid", &self.ssid.as_str())
            .field("password", &if self.password.is_empty() { "none" } else { "set" })
            .field("ntp_server", &self.ntp_server.as_str())
            .field("mqtt_host", &self.mqtt_host.as_str())
            .field("mqtt_port", &self.mqtt_port)
            .field("mqtt_tls", &self.mqtt_tls)
            .field("mqtt_tls_insecure", &self.mqtt_tls_insecure)
            .field("mqtt_no_commands", &self.mqtt_no_commands)
            .field("mqtt_ca", &self.mqtt_ca)
            .field("mqtt_user", &self.mqtt_user.as_str())
            .field("mqtt_password", &if self.mqtt_password.is_empty() { "none" } else { "set" })
            .field("mqtt_prefix", &self.mqtt_prefix.as_str())
            .field("admin_frame", &self.admin_frame.as_str())
            .field("https_key", &if self.https_key.is_none() { "none" } else { "set" })
            .field("admin_password", &self.admin_password_shown())
            .field("admin_hash", &self.admin_hash)
            .field("session_key", &if self.session_key.is_none() { "none" } else { "set" })
            .field("set", &self.set)
            .finish()
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for Network {
    fn format(&self, f: defmt::Formatter<'_>) {
        defmt::write!(
            f,
            "root {=bool}, Wi-Fi {=str} (password {=str}), NTP {=str}, MQTT {=str}:{=u16}{=str}{=str} (user {=str}, password {=str}, prefix {=str}), admin page framed by {=str}, HTTPS key {=str}, password {=str}, session key {=str}",
            self.root,
            self.ssid.as_str(),
            if self.password.is_empty() { "none" } else { "set" },
            self.ntp_server(),
            self.mqtt_host.as_str(),
            self.mqtt_port_or_default(),
            if self.mqtt_tls { " over TLS" } else { "" },
            match (self.mqtt_tls_insecure, self.mqtt_ca.is_empty()) {
                (true, _) => ", certificate unchecked",
                (false, false) => ", own root",
                (false, true) => "",
            },
            self.mqtt_user.as_str(),
            if self.mqtt_password.is_empty() { "none" } else { "set" },
            self.prefix(),
            self.frame_ancestors(),
            if self.https_key.is_none() { "none" } else { "set" },
            self.admin_password_shown(),
            if self.session_key.is_none() { "none" } else { "set" }
        );
    }
}

/// What to join. Its `Debug` and `defmt::Format` never show the password.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Wifi {
    /// The network's name.
    pub ssid: Text<SSID_BYTES>,
    /// Its password, empty for an open network.
    pub password: Text<PASSWORD_BYTES>,
}

impl Wifi {
    /// The network `ssid` with `password`, where it has a name and the
    /// Wi-Fi takes the password: none, 8 to 63 characters, or a key of 64
    /// hex digits.
    pub fn of(ssid: Text<SSID_BYTES>, password: Text<PASSWORD_BYTES>) -> Option<Wifi> {
        (!ssid.is_empty() && valid_password(password.as_str())).then_some(Wifi { ssid, password })
    }
}

impl core::fmt::Debug for Wifi {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Wifi").field("ssid", &self.ssid.as_str()).finish_non_exhaustive()
    }
}

impl Network {
    /// Not the root, no network, the default NTP server; nothing set.
    pub const DEFAULT: Network = Network {
        root: false,
        ssid: Text::EMPTY,
        password: Text::EMPTY,
        ntp_server: Text::EMPTY,
        mqtt_host: Text::EMPTY,
        mqtt_port: 0,
        mqtt_tls: false,
        mqtt_tls_insecure: false,
        mqtt_no_commands: false,
        mqtt_ca: Ca::NONE,
        mqtt_user: Text::EMPTY,
        mqtt_password: Text::EMPTY,
        mqtt_prefix: Text::EMPTY,
        admin_frame: Text::EMPTY,
        https_key: None,
        admin_password: Text::EMPTY,
        admin_hash: None,
        session_key: None,
        set: Set::NONE,
    };

    /// What the log shows of the admin page's password: whether it is set,
    /// or waits to be hashed.
    const fn admin_password_shown(&self) -> &'static str {
        match (self.admin_password.is_empty(), self.admin_hash.is_some()) {
            (false, _) => "pending",
            (true, true) => "set",
            (true, false) => "none",
        }
    }

    /// The admin page's password as written, while the firmware has not
    /// hashed it yet ([`Network::with_admin_hash`]).
    pub const fn admin_password_pending(&self) -> Option<&Text<{ password::MAX_BYTES }>> {
        if self.admin_password.is_empty() { None } else { Some(&self.admin_password) }
    }

    /// The admin page's password, hashed, once one is set.
    pub const fn admin_hash(&self) -> Option<&PasswordHash> {
        self.admin_hash.as_ref()
    }

    /// With `hash` as the admin page's password, the firmware's hash of
    /// `password`, where that is still the password waiting: one written
    /// meanwhile waits on. A new password drops the session key, which
    /// logs everyone out.
    #[must_use]
    pub fn with_admin_hash(self, password: &Text<{ password::MAX_BYTES }>, hash: PasswordHash) -> Network {
        if self.admin_password_pending() != Some(password) {
            return self;
        }
        Network { admin_password: Text::EMPTY, admin_hash: Some(hash), session_key: None, ..self }
    }

    /// With `hash` as the admin page's password, changed on the page, and
    /// `key` as the session key that logs everyone else out. One written over
    /// the bus and not hashed yet waits on, and replaces it.
    #[must_use]
    pub const fn with_admin_password_changed(self, hash: PasswordHash, key: [u8; session::KEY_BYTES]) -> Network {
        Network { admin_hash: Some(hash), session_key: Some(key), ..self }
    }

    /// The key that signs the admin page's sessions, once the firmware made
    /// one.
    pub const fn session_key(&self) -> Option<&[u8; session::KEY_BYTES]> {
        self.session_key.as_ref()
    }

    /// With the session key `key`, or none, which has the firmware make a
    /// new one and ends every session. It is no setting: `network_set`
    /// does not show it.
    #[must_use]
    pub const fn with_session_key(self, key: Option<[u8; session::KEY_BYTES]>) -> Network {
        Network { session_key: key, ..self }
    }

    /// The origins that may frame the admin page, as CSP's `frame-ancestors`
    /// takes them: the setting, or [`DEFAULT_FRAME`].
    pub fn frame_ancestors(&self) -> &str {
        frame_ancestors(&self.admin_frame)
    }

    /// The HTTPS server's key, once the firmware made one.
    pub const fn https_key(&self) -> Option<&[u8; KEY_BYTES]> {
        self.https_key.as_ref()
    }

    /// With the HTTPS server's key `key`, or none, which has the firmware
    /// make a new one. It is no setting: `network_set` does not show it.
    #[must_use]
    pub const fn with_https_key(self, key: Option<[u8; KEY_BYTES]>) -> Network {
        Network { https_key: key, ..self }
    }

    /// The broker to publish to: only the root's, and only one with a host.
    pub fn mqtt(&self) -> Option<Mqtt<'_>> {
        (self.root && !self.mqtt_host.is_empty()).then(|| Mqtt {
            host: self.mqtt_host.as_str(),
            port: self.mqtt_port_or_default(),
            tls: self.mqtt_tls,
            insecure: self.mqtt_tls_insecure,
            commands: !self.mqtt_no_commands,
            ca: self.mqtt_ca.der(),
            user: self.mqtt_user.as_str(),
            password: self.mqtt_password.as_str(),
            prefix: self.prefix(),
        })
    }

    /// The broker's port: the setting, or [`DEFAULT_MQTT_PORT`] or
    /// [`DEFAULT_MQTT_TLS_PORT`] as `mqtt_tls` says.
    pub const fn mqtt_port_or_default(&self) -> u16 {
        match (self.mqtt_port, self.mqtt_tls) {
            (0, false) => DEFAULT_MQTT_PORT,
            (0, true) => DEFAULT_MQTT_TLS_PORT,
            (port, _) => port,
        }
    }

    /// The topics' prefix: the setting, or [`DEFAULT_PREFIX`].
    pub fn prefix(&self) -> &str {
        if self.mqtt_prefix.is_empty() { DEFAULT_PREFIX } else { self.mqtt_prefix.as_str() }
    }

    /// The network to join: only the root's, and only one with a name.
    pub fn wifi(&self) -> Option<Wifi> {
        (self.root && !self.ssid.is_empty()).then_some(Wifi { ssid: self.ssid, password: self.password })
    }

    /// With `wifi` as the network to join.
    #[must_use]
    pub const fn with_wifi(self, wifi: Wifi) -> Network {
        let password = bit(network_set::WIFI_PASSWORD);
        let set = self.set.union(bit(network_set::WIFI_SSID));
        let set = if wifi.password.is_empty() { set.without(password) } else { set.union(password) };
        Network { ssid: wifi.ssid, password: wifi.password, set, ..self }
    }

    /// With `ntp_server` as the setting, none where it is empty.
    #[must_use]
    pub const fn with_ntp_server(self, ntp_server: Text<NTP_BYTES>) -> Network {
        let bit = bit(network_set::NTP_SERVER);
        let set = if ntp_server.is_empty() { self.set.without(bit) } else { self.set.union(bit) };
        Network { ntp_server, set, ..self }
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
            a if a == co::ROOT.addr => return Some(u16::from(self.root)),
            a if a == co::NETWORK_SET.addr => return Some(u16::try_from(self.set.bits()).unwrap_or(u16::MAX)),
            a if a == co::MQTT_PORT.addr => return Some(self.mqtt_port),
            a if a == co::MQTT_TLS.addr => return Some(u16::from(self.mqtt_tls)),
            a if a == co::MQTT_TLS_INSECURE.addr => return Some(u16::from(self.mqtt_tls_insecure)),
            a if a == co::MQTT_NO_COMMANDS.addr => return Some(u16::from(self.mqtt_no_commands)),
            a if co::RANGE_MQTT_CA.contains(a) => return Some(self.mqtt_ca.word(usize::from(a - MQTT_CA))),
            _ => {}
        }
        let (start, ..) = text(addr)?;
        let i = usize::from(addr - start);
        Some(match start {
            SSID => self.ssid.word(i),
            NTP_SERVER => self.ntp_server.word(i),
            MQTT_HOST => self.mqtt_host.word(i),
            MQTT_USER => self.mqtt_user.word(i),
            MQTT_PREFIX => self.mqtt_prefix.word(i),
            ADMIN_FRAME => self.admin_frame.word(i),
            // The passwords.
            _ => 0,
        })
    }

    /// With `change` of the MQTT broker's settings, all of it; `None` where
    /// the prefix is none the topics can start with, or the port is the
    /// register's "not available".
    #[must_use]
    pub fn with_mqtt(self, change: &MqttChange) -> Option<Network> {
        let mut n = self;
        if change.port == Some(na::U16) || change.prefix.is_some_and(|prefix| !valid_prefix(prefix.as_str())) {
            return None;
        }
        if let Some(port) = change.port {
            n = n.with_mqtt_port(u32::from(if port == 0 { na::U16 } else { port }));
        }
        if let Some(tls) = change.tls {
            n = n.with_mqtt_tls(tls.bits());
        }
        if let Some(insecure) = change.insecure {
            n = n.with_mqtt_tls_insecure(insecure.bits());
        }
        if let Some(no_commands) = change.no_commands {
            n = n.with_mqtt_no_commands(no_commands.bits());
        }
        n.put(|n| &mut n.mqtt_host, change.host, network_set::MQTT_HOST);
        n.put(|n| &mut n.mqtt_user, change.user, network_set::MQTT_USER);
        n.put(|n| &mut n.mqtt_password, change.password, network_set::MQTT_PASSWORD);
        n.put(|n| &mut n.mqtt_prefix, change.prefix, network_set::MQTT_PREFIX);
        Some(n)
    }

    /// Set a text setting to `text`, where there is one, with its
    /// `network_set` bit `mask`: an empty one is not set.
    fn put<const N: usize>(&mut self, field: fn(&mut Network) -> &mut Text<N>, text: Option<Text<N>>, mask: u16) {
        if let Some(text) = text {
            *field(self) = text;
            self.set = if text.is_empty() { self.set.without(bit(mask)) } else { self.set.union(bit(mask)) };
        }
    }

    /// With `frame` as the origins that may frame the admin page, none for
    /// the default; `None` where CSP could not take it as it stands.
    #[must_use]
    pub fn with_admin_frame(self, frame: Text<FRAME_BYTES>) -> Option<Network> {
        let mut n = self;
        n.put(|n| &mut n.admin_frame, Some(frame), network_set::ADMIN_FRAME);
        valid_frame(frame.as_str()).then_some(n)
    }

    /// With `ca` as the owner's root certificate for the broker, or none.
    #[must_use]
    pub fn with_mqtt_ca(self, mqtt_ca: Ca) -> Network {
        let set = bit(network_set::MQTT_CA);
        let set = if mqtt_ca.is_empty() { self.set.without(set) } else { self.set.union(set) };
        Network { mqtt_ca, set, ..self }
    }

    /// Whether the MQTT broker has a password set.
    pub const fn has_mqtt_password(&self) -> bool {
        !self.mqtt_password.is_empty()
    }

    /// With `mqtt_port` written as `bits`: a port sets it, its "not
    /// available" resets it. The value is in the register's range, as the
    /// request checked.
    #[must_use]
    pub fn with_mqtt_port(self, bits: u32) -> Network {
        let bit = bit(network_set::MQTT_PORT);
        match u16::try_from(bits) {
            Ok(port) if port != na::U16 => Network { mqtt_port: port, set: self.set.union(bit), ..self },
            _ => Network { mqtt_port: 0, set: self.set.without(bit), ..self },
        }
    }

    /// With `mqtt_tls` written as `bits`: 0 or 1 sets it, its "not
    /// available" resets it. The value is in the register's range, as the
    /// request checked.
    #[must_use]
    pub fn with_mqtt_tls(self, bits: u32) -> Network {
        let bit = bit(network_set::MQTT_TLS);
        if bits == u32::from(na::U16) {
            Network { mqtt_tls: false, set: self.set.without(bit), ..self }
        } else {
            Network { mqtt_tls: bits != 0, set: self.set.union(bit), ..self }
        }
    }

    /// With `mqtt_tls_insecure` written as `bits`: 0 or 1 sets it, its
    /// "not available" resets it. The value is in the register's range, as
    /// the request checked.
    #[must_use]
    pub fn with_mqtt_tls_insecure(self, bits: u32) -> Network {
        let bit = bit(network_set::MQTT_TLS_INSECURE);
        if bits == u32::from(na::U16) {
            Network { mqtt_tls_insecure: false, set: self.set.without(bit), ..self }
        } else {
            Network { mqtt_tls_insecure: bits != 0, set: self.set.union(bit), ..self }
        }
    }

    /// The registers of one word each that are settings, which
    /// [`Network::with_word`] takes.
    pub const WORDS: [&Reg; 5] =
        [&co::ROOT, &co::MQTT_PORT, &co::MQTT_TLS, &co::MQTT_TLS_INSECURE, &co::MQTT_NO_COMMANDS];

    /// With `reg`, one of [`Network::WORDS`], written as `bits`, which are in
    /// its range or its "not available", as the request checked; as it is
    /// for any other.
    #[must_use]
    pub fn with_word(self, reg: &Reg, bits: u32) -> Network {
        match reg.addr {
            a if a == co::ROOT.addr => self.with_root(bits),
            a if a == co::MQTT_PORT.addr => self.with_mqtt_port(bits),
            a if a == co::MQTT_TLS.addr => self.with_mqtt_tls(bits),
            a if a == co::MQTT_TLS_INSECURE.addr => self.with_mqtt_tls_insecure(bits),
            a if a == co::MQTT_NO_COMMANDS.addr => self.with_mqtt_no_commands(bits),
            _ => self,
        }
    }

    /// With `mqtt_no_commands` written as `bits`: 0 or 1 sets it, its "not
    /// available" resets it. The value is in the register's range, as the
    /// request checked.
    #[must_use]
    pub fn with_mqtt_no_commands(self, bits: u32) -> Network {
        let bit = bit(network_set::MQTT_NO_COMMANDS);
        if bits == u32::from(na::U16) {
            Network { mqtt_no_commands: false, set: self.set.without(bit), ..self }
        } else {
            Network { mqtt_no_commands: bits != 0, set: self.set.union(bit), ..self }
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
        if co::RANGE_MQTT_CA.contains(start) {
            let Some(mqtt_ca) = self.mqtt_ca.written(usize::from(start - MQTT_CA), values) else {
                return Some(Err(Exception::IllegalDataAddress));
            };
            return Some(Ok(self.with_mqtt_ca(mqtt_ca)));
        }
        let (first, len, bit) = text(start)?;
        let n = usize::from(start - first);
        if n + values.len() > usize::from(len) {
            return Some(Err(Exception::IllegalDataAddress));
        }
        let mut network = *self;
        let empty = match first {
            SSID => written(&mut network.ssid, n, values, |_| true),
            PASSWORD => written(&mut network.password, n, values, valid_password),
            NTP_SERVER => written(&mut network.ntp_server, n, values, |_| true),
            MQTT_HOST => written(&mut network.mqtt_host, n, values, |_| true),
            MQTT_USER => written(&mut network.mqtt_user, n, values, |_| true),
            MQTT_PASSWORD => written(&mut network.mqtt_password, n, values, |_| true),
            MQTT_PREFIX => written(&mut network.mqtt_prefix, n, values, valid_prefix),
            ADMIN_FRAME => written(&mut network.admin_frame, n, values, valid_frame),
            // Only the root hashes it, on its network's core: elsewhere it
            // would wait in RAM as written for good.
            _ if !self.root && values.iter().any(|&v| v != 0) => None,
            _ => written(&mut network.admin_password, n, values, |p| p.is_empty() || password::valid(p)),
        };
        let Some(empty) = empty else { return Some(Err(Exception::IllegalDataValue)) };
        if first == ADMIN_PASSWORD && empty {
            // None: nobody can log in, and nobody stays logged in.
            network.admin_hash = None;
            network.session_key = None;
        }
        network.set = if empty { network.set.without(self::bit(bit)) } else { network.set.union(self::bit(bit)) };
        Some(Ok(network))
    }
}

/// The text `addr` lies in: where it starts, its length, and its bit.
fn text(addr: u16) -> Option<(u16, u16, u16)> {
    TEXTS.into_iter().find(|&(start, len, _)| (start..start + len).contains(&addr))
}

/// Write `values` into `text` from its register `n`, if that leaves a text
/// `valid` takes: whether it is now empty. `None` where it would not be
/// valid, and `text` is left as it was.
fn written<const N: usize>(text: &mut Text<N>, n: usize, values: &[u16], valid: fn(&str) -> bool) -> Option<bool> {
    let new = text.written(n, values).filter(|t| valid(t.as_str()))?;
    *text = new;
    Some(new.is_empty())
}

/// Whether `prefix` is one the topics can start with: none (the default),
/// or printable ASCII without MQTT's wildcards `+` and `#`, and without a
/// `/` at either end, which would make an empty level.
fn valid_prefix(prefix: &str) -> bool {
    prefix.bytes().all(|b| (0x21..=0x7E).contains(&b) && b != b'+' && b != b'#')
        && !prefix.starts_with('/')
        && !prefix.ends_with('/')
}

/// The origins that may frame the admin page, as the setting `admin_frame`
/// holds them: [`DEFAULT_FRAME`] where it holds none. For a platform that
/// copies only the text out of the configuration.
pub fn frame_ancestors(admin_frame: &Text<FRAME_BYTES>) -> &str {
    if admin_frame.is_empty() { DEFAULT_FRAME } else { admin_frame.as_str() }
}

/// Whether `frame` is one CSP's `frame-ancestors` can take as it stands:
/// none (the default), or sources separated by spaces, printable ASCII
/// without `;` or `,`, which would end the directive or the header's value.
fn valid_frame(frame: &str) -> bool {
    frame.bytes().all(|b| (0x20..=0x7E).contains(&b) && b != b';' && b != b',')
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
        if self.set.union(bit(network_set::MQTT_PORT)) == self.set {
            stored::put_register(w, OWN, &co::MQTT_PORT, u32::from(self.mqtt_port))?;
        }
        if self.set.union(bit(network_set::MQTT_TLS)) == self.set {
            stored::put_register(w, OWN, &co::MQTT_TLS, u32::from(self.mqtt_tls))?;
        }
        if self.set.union(bit(network_set::MQTT_TLS_INSECURE)) == self.set {
            stored::put_register(w, OWN, &co::MQTT_TLS_INSECURE, u32::from(self.mqtt_tls_insecure))?;
        }
        if self.set.union(bit(network_set::MQTT_NO_COMMANDS)) == self.set {
            stored::put_register(w, OWN, &co::MQTT_NO_COMMANDS, u32::from(self.mqtt_no_commands))?;
        }
        if !self.mqtt_ca.is_empty() {
            w.put(stored::MQTT_CA, self.mqtt_ca.stored())?;
        }
        if let Some(key) = &self.https_key {
            w.put(stored::HTTPS_KEY, key)?;
        }
        if let Some(hash) = &self.admin_hash {
            w.put(stored::ADMIN_HASH, &hash.to_bytes())?;
        }
        if let Some(key) = &self.session_key {
            w.put(stored::SESSION_KEY, key)?;
        }
        let texts: [(u16, &[u8]); 8] = [
            (stored::WIFI_SSID, self.ssid.bytes()),
            (stored::WIFI_PASSWORD, self.password.bytes()),
            (stored::NTP_SERVER, self.ntp_server.bytes()),
            (stored::MQTT_HOST, self.mqtt_host.bytes()),
            (stored::MQTT_USER, self.mqtt_user.bytes()),
            (stored::MQTT_PASSWORD, self.mqtt_password.bytes()),
            (stored::MQTT_PREFIX, self.mqtt_prefix.bytes()),
            (stored::ADMIN_FRAME, self.admin_frame.bytes()),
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
        if let Some(port) = stored::register(entries, OWN, &co::MQTT_PORT) {
            network = network.with_mqtt_port(port);
        }
        if let Some(bits) = stored::register(entries, OWN, &co::MQTT_TLS) {
            network = network.with_mqtt_tls(bits);
        }
        if let Some(bits) = stored::register(entries, OWN, &co::MQTT_TLS_INSECURE) {
            network = network.with_mqtt_tls_insecure(bits);
        }
        if let Some(bits) = stored::register(entries, OWN, &co::MQTT_NO_COMMANDS) {
            network = network.with_mqtt_no_commands(bits);
        }
        if let Some(ca) = entries.get(stored::MQTT_CA).and_then(Ca::from_bytes).filter(|ca| !ca.is_empty()) {
            network.mqtt_ca = ca;
            network.set = network.set.union(bit(network_set::MQTT_CA));
        }
        let mqtt = |tag| entries.get(tag).and_then(Text::<MQTT_BYTES>::from_bytes).filter(|t| !t.is_empty());
        if let Some(host) = mqtt(stored::MQTT_HOST) {
            network.mqtt_host = host;
            network.set = network.set.union(bit(network_set::MQTT_HOST));
        }
        if let Some(user) = mqtt(stored::MQTT_USER) {
            network.mqtt_user = user;
            network.set = network.set.union(bit(network_set::MQTT_USER));
        }
        if let Some(password) = mqtt(stored::MQTT_PASSWORD) {
            network.mqtt_password = password;
            network.set = network.set.union(bit(network_set::MQTT_PASSWORD));
        }
        if let Some(prefix) = entries
            .get(stored::MQTT_PREFIX)
            .and_then(Text::<PREFIX_BYTES>::from_bytes)
            .filter(|t| !t.is_empty() && valid_prefix(t.as_str()))
        {
            network.mqtt_prefix = prefix;
            network.set = network.set.union(bit(network_set::MQTT_PREFIX));
        }
        if let Some(frame) = entries
            .get(stored::ADMIN_FRAME)
            .and_then(Text::<FRAME_BYTES>::from_bytes)
            .filter(|t| !t.is_empty() && valid_frame(t.as_str()))
        {
            network.admin_frame = frame;
            network.set = network.set.union(bit(network_set::ADMIN_FRAME));
        }
        network.https_key = entries.get(stored::HTTPS_KEY).and_then(|key| key.try_into().ok());
        if let Some(hash) = entries.get(stored::ADMIN_HASH).and_then(PasswordHash::from_bytes) {
            network.admin_hash = Some(hash);
            network.set = network.set.union(bit(network_set::ADMIN_PASSWORD));
        }
        network.session_key = entries.get(stored::SESSION_KEY).and_then(|key| key.try_into().ok());
        network
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        let root = stored::takes(OWN, &[&co::ROOT], tag, value) && value != na::U16.to_be_bytes();
        let ssid = tag == stored::WIFI_SSID && Text::<SSID_BYTES>::from_bytes(value).is_some_and(|t| !t.is_empty());
        let password = tag == stored::WIFI_PASSWORD
            && Text::<PASSWORD_BYTES>::from_bytes(value).is_some_and(|t| !t.is_empty() && valid_password(t.as_str()));
        let ntp = tag == stored::NTP_SERVER && Text::<NTP_BYTES>::from_bytes(value).is_some_and(|t| !t.is_empty());
        let mqtt_words = [&co::MQTT_PORT, &co::MQTT_TLS, &co::MQTT_TLS_INSECURE, &co::MQTT_NO_COMMANDS];
        let port = stored::takes(OWN, &mqtt_words, tag, value) && value != na::U16.to_be_bytes();
        let ca = tag == stored::MQTT_CA && Ca::from_bytes(value).is_some_and(|ca| !ca.is_empty());
        let mqtt = [stored::MQTT_HOST, stored::MQTT_USER, stored::MQTT_PASSWORD].contains(&tag)
            && Text::<MQTT_BYTES>::from_bytes(value).is_some_and(|t| !t.is_empty());
        let prefix = tag == stored::MQTT_PREFIX
            && Text::<PREFIX_BYTES>::from_bytes(value).is_some_and(|t| !t.is_empty() && valid_prefix(t.as_str()));
        let frame = tag == stored::ADMIN_FRAME
            && Text::<FRAME_BYTES>::from_bytes(value).is_some_and(|t| !t.is_empty() && valid_frame(t.as_str()));
        let key = tag == stored::HTTPS_KEY && value.len() == KEY_BYTES;
        let admin = tag == stored::ADMIN_HASH && PasswordHash::from_bytes(value).is_some();
        let session = tag == stored::SESSION_KEY && value.len() == session::KEY_BYTES;
        root || ssid || password || ntp || port || ca || mqtt || prefix || frame || key || admin || session
    }
}

/// What a change does to a switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Sets it off.
    Off,
    /// Sets it on.
    On,
    /// Takes it back to its default: no longer set.
    Default,
}

impl Switch {
    /// What a write of its register would be.
    const fn bits(self) -> u32 {
        match self {
            Switch::Off => 0,
            Switch::On => 1,
            Switch::Default => na::U16 as u32,
        }
    }

    /// The other way round; the default stays one.
    #[must_use]
    pub const fn inverted(self) -> Switch {
        match self {
            Switch::Off => Switch::On,
            Switch::On => Switch::Off,
            Switch::Default => Switch::Default,
        }
    }
}

impl From<bool> for Switch {
    fn from(on: bool) -> Switch {
        if on { Switch::On } else { Switch::Off }
    }
}

/// What a change of the MQTT broker's settings sets, as the admin page asks
/// for one: `None` leaves a setting as it is, an empty text or port 0 takes
/// it back to its default.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct MqttChange {
    /// The broker's host name or address; empty turns MQTT off.
    pub host: Option<Text<MQTT_BYTES>>,
    /// Its port.
    pub port: Option<u16>,
    /// Whether to talk TLS to it.
    pub tls: Option<Switch>,
    /// Whether to take a broker whose certificate does not check.
    pub insecure: Option<Switch>,
    /// Whether to take no command from it.
    pub no_commands: Option<Switch>,
    /// The user; empty connects without one.
    pub user: Option<Text<MQTT_BYTES>>,
    /// Its password.
    pub password: Option<Text<MQTT_BYTES>>,
    /// The topics' prefix.
    pub prefix: Option<Text<PREFIX_BYTES>>,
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
    /// Where the link to the MQTT broker stands ([`Self::with_mqtt`]).
    pub mqtt: MqttState,
    /// Why the last try to reach the broker failed, or its connection
    /// ended, kept while the next one is made.
    pub mqtt_failed: Option<MqttState>,
    /// Where the admin page's HTTPS server stands.
    pub https: HttpsState,
    /// The SHA-256 of the certificate it serves, while it has one.
    pub fingerprint: Option<[u8; 32]>,
    /// What that certificate says, where it is the owner's own; `None` for
    /// the root's, self-signed.
    pub certificate: Option<Served>,
}

impl Status {
    /// Off: nothing joined, nothing synced.
    pub const OFF: Status = Status {
        wifi: WifiState::Off,
        rssi_dbm: None,
        address: None,
        ntp_synced_ms: None,
        ntp_server: None,
        mqtt: MqttState::Off,
        mqtt_failed: None,
        https: HttpsState::Off,
        fingerprint: None,
        certificate: None,
    };

    /// With the link to the MQTT broker now at `mqtt`: a failure stays told
    /// while the next try connects, so that it is not seen only between two.
    #[must_use]
    pub const fn with_mqtt(self, mqtt: MqttState) -> Status {
        let mqtt_failed = match mqtt {
            MqttState::Unreachable | MqttState::Refused | MqttState::TlsFailed => Some(mqtt),
            MqttState::Connecting => self.mqtt_failed,
            MqttState::Off | MqttState::Waiting | MqttState::Online => None,
        };
        Status { mqtt, mqtt_failed, ..self }
    }

    /// Register `addr` of the status on the network page, at `now_ms`;
    /// `None` elsewhere.
    pub fn word(&self, addr: u16, now_ms: u64) -> Option<u16> {
        let [o1, o2, o3, o4] = self.address.unwrap_or_default();
        let (source, [n1, n2, n3, n4]) = self.ntp_server.unwrap_or((NtpSource::None, [0; 4]));
        match addr {
            a if a == co::NTP_SOURCE.addr => Some(source.raw()),
            a if a == co::MQTT_STATE.addr => Some(self.mqtt.raw()),
            a if a == co::NTP_ADDRESS.addr => Some(u16::from_be_bytes([n1, n2])),
            a if a == co::NTP_ADDRESS.addr + 1 => Some(u16::from_be_bytes([n3, n4])),
            a if a == co::WIFI_STATE.addr => Some(self.wifi.raw()),
            a if a == co::WIFI_RSSI.addr => Some(self.rssi_dbm.unwrap_or(na::I16).cast_unsigned()),
            a if a == co::IP_ADDRESS.addr => Some(u16::from_be_bytes([o1, o2])),
            a if a == co::IP_ADDRESS.addr + 1 => Some(u16::from_be_bytes([o3, o4])),
            a if a == co::HTTPS_STATE.addr => Some(self.https.raw()),
            a if (FINGERPRINT..FINGERPRINT + 16).contains(&a) => {
                let i = usize::from(a - FINGERPRINT);
                Some(self.fingerprint.map_or(0, |f| u16::from_be_bytes([f[2 * i], f[2 * i + 1]])))
            }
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

    fn write(network: &Network, start: u16, text: &str, len: usize) -> Result<Network, Exception> {
        network.written(start, &words(text, len)).unwrap()
    }

    #[test]
    fn only_the_root_with_a_network_named_joins_it() {
        let mut n = Network::DEFAULT;
        assert_eq!(n.wifi(), None);
        n = write(&n, SSID, "home", 16).unwrap();
        assert_eq!(n.wifi(), None, "not the root");
        n = n.with_root(1);
        assert_eq!(n.wifi(), Some(Wifi { ssid: Text::of("home").unwrap(), password: Text::EMPTY }), "an open network");
        n = write(&n, PASSWORD, "correct horse", 32).unwrap();
        assert_eq!(n.wifi().unwrap().password.as_str(), "correct horse");
        assert_eq!(n.ntp_server(), DEFAULT_NTP_SERVER);
        n = write(&n, NTP_SERVER, "ntp.example", 32).unwrap();
        assert_eq!(n.ntp_server(), "ntp.example");
        assert_eq!(n.with_root(0).wifi(), None);
    }

    #[test]
    fn the_password_is_write_only_and_must_be_one_the_wifi_takes() {
        let n = write(&Network::DEFAULT, PASSWORD, "correct horse", 32).unwrap();
        assert!((PASSWORD..PASSWORD + 32).all(|a| n.word(a) == Some(0)), "it reads 0");
        assert_eq!(n.word(co::NETWORK_SET.addr), Some(network_set::WIFI_PASSWORD), "set shows");
        assert_eq!(write(&n, PASSWORD, "short", 32), Err(Exception::IllegalDataValue), "under 8");
        assert_eq!(write(&n, PASSWORD, &"a".repeat(64), 32), Ok(write(&n, PASSWORD, &"a".repeat(64), 32).unwrap()));
        assert_eq!(write(&n, PASSWORD, &"g".repeat(64), 32), Err(Exception::IllegalDataValue), "64, not hex");
        let cleared = write(&n, PASSWORD, "", 32).unwrap();
        assert_eq!(cleared.word(co::NETWORK_SET.addr), Some(0), "all 0 resets it");
    }

    /// What the admin page sets is what the bus would have set.
    #[test]
    fn a_network_set_whole_is_as_its_registers_written() {
        let by_bus = write(&Network::DEFAULT.with_root(1), SSID, "home", 16).unwrap();
        let by_bus = write(&by_bus, PASSWORD, "correct horse", 32).unwrap();
        let by_bus = write(&by_bus, NTP_SERVER, "ntp.example", 32).unwrap();
        let of = |ssid, password| Wifi::of(Text::of(ssid).unwrap(), Text::of(password).unwrap());
        let n = Network::DEFAULT.with_root(1).with_wifi(of("home", "correct horse").unwrap());
        assert_eq!(n.with_ntp_server(Text::of("ntp.example").unwrap()), by_bus);
        let open = write(&by_bus, PASSWORD, "", 32).unwrap();
        assert_eq!(by_bus.with_wifi(of("home", "").unwrap()), open);
        assert_eq!(open.with_ntp_server(Text::EMPTY), write(&open, NTP_SERVER, "", 32).unwrap());
        assert_eq!((of("", "correct horse"), of("home", "short")), (None, None));
    }

    #[test]
    fn a_text_write_lies_within_one_text() {
        let n = Network::DEFAULT;
        assert_eq!(n.written(SSID + 15, &[0, 0]), Some(Err(Exception::IllegalDataAddress)), "into the password");
        assert_eq!(n.written(co::ROOT.addr, &[1]), None, "not a text");
        let n = write(&n, SSID, "Dom", 16).unwrap();
        assert_eq!(n.word(SSID), Some(u16::from_be_bytes(*b"Do")));
        assert_eq!(n.word(SSID + 1), Some(u16::from_be_bytes(*b"m\0")));
        assert_eq!(n.written(SSID, &[0x0100]), Some(Err(Exception::IllegalDataValue)), "a 0 byte inside");
    }

    #[test]
    fn what_was_set_is_stored_and_read_back_the_rest_at_its_default() {
        let n = write(&Network::DEFAULT.with_root(1), SSID, "home", 16).unwrap();
        let n = write(&n, PASSWORD, "correct horse", 32).unwrap();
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
    fn the_https_key_is_stored_never_read_and_never_shown() {
        let n = Network::DEFAULT.with_https_key(Some([7; KEY_BYTES]));
        assert_eq!(n.set, Set::NONE, "no setting");
        assert!((co::RANGE_ADMIN.first..=co::RANGE_ADMIN.last).all(|a| n.word(a).unwrap_or(0) == 0));
        assert!(!format!("{n:?}").contains("7, 7"), "{n:?}");
        let mut buf = [0; 512];
        let mut w = Writer::new(&mut buf).unwrap();
        n.encode(&mut w).unwrap();
        let payload = w.finish();
        assert_eq!(Network::from_payload(payload).https_key(), Some(&[7; KEY_BYTES]));
        assert!(Network::takes(stored::HTTPS_KEY, &[7; KEY_BYTES]));
        assert!(!Network::takes(stored::HTTPS_KEY, &[7; 31]), "not a key");
        assert_eq!(Network::from_payload(&[]).https_key(), None);
    }

    #[test]
    fn the_admin_password_waits_to_be_hashed_and_only_its_hash_is_stored() {
        let n = write(&Network::DEFAULT.with_root(1), ADMIN_PASSWORD, "correct horse", 32).unwrap();
        assert_eq!(n.word(co::NETWORK_SET.addr), Some(network_set::ROOT | network_set::ADMIN_PASSWORD));
        assert!((ADMIN_PASSWORD..ADMIN_PASSWORD + 32).all(|a| n.word(a) == Some(0)), "write-only");
        let pending = *n.admin_password_pending().unwrap();
        assert_eq!(pending.as_str(), "correct horse");
        assert!(format!("{n:?}").contains("admin_password: \"pending\""), "{n:?}");
        assert!(!format!("{n:?}").contains("horse"), "{n:?}");
        let mut buf = [0; 512];
        let mut w = Writer::new(&mut buf).unwrap();
        n.encode(&mut w).unwrap();
        let payload = w.finish();
        assert!(!payload.windows(5).any(|w| w == b"horse"), "never stored as written");
        assert_eq!(Network::from_payload(payload).admin_hash(), None, "lost with a restart before its hash");

        let n = n.with_session_key(Some([4; session::KEY_BYTES]));
        let hash = PasswordHash::new(b"correct horse", [1; password::SALT_BYTES], 10);
        let hashed = n.with_admin_hash(&pending, hash);
        assert_eq!((hashed.admin_password_pending(), hashed.admin_hash()), (None, Some(&hash)));
        assert_eq!(hashed.session_key(), None, "a new password logs everyone out");
        let mut w = Writer::new(&mut buf).unwrap();
        hashed.with_session_key(Some([4; session::KEY_BYTES])).encode(&mut w).unwrap();
        let payload = w.finish();
        let back = Network::from_payload(payload);
        assert_eq!(back.admin_hash(), Some(&hash));
        assert_eq!(back.session_key(), Some(&[4; session::KEY_BYTES]));
        assert_eq!(back.word(co::NETWORK_SET.addr), Some(network_set::ROOT | network_set::ADMIN_PASSWORD));
        for e in read(payload).entries().unwrap() {
            assert!(Network::takes(e.tag, e.value), "it takes what it wrote: 0x{:04X}", e.tag);
        }
        assert!(!Network::takes(stored::ADMIN_HASH, &[0; 10]), "no hash");
    }

    #[test]
    fn only_the_root_takes_an_admin_password() {
        let off = Network::DEFAULT;
        assert_eq!(write(&off, ADMIN_PASSWORD, "correct horse", 32), Err(Exception::IllegalDataValue));
        assert!(write(&off, ADMIN_PASSWORD, "", 32).is_ok(), "none, anywhere");
        assert!(write(&off.with_root(1), ADMIN_PASSWORD, "correct horse", 32).is_ok());
    }

    #[test]
    fn a_password_written_meanwhile_waits_on() {
        let n = write(&Network::DEFAULT.with_root(1), ADMIN_PASSWORD, "first password", 32).unwrap();
        let first = *n.admin_password_pending().unwrap();
        let n = write(&n, ADMIN_PASSWORD, "second password", 32).unwrap();
        let hash = PasswordHash::new(b"first password", [1; password::SALT_BYTES], 10);
        let n = n.with_admin_hash(&first, hash);
        assert_eq!(n.admin_password_pending().map(Text::as_str), Some("second password"));
        assert_eq!(n.admin_hash(), None);
    }

    #[test]
    fn an_admin_password_has_8_to_64_bytes_and_none_ends_every_session() {
        assert_eq!(
            write(&Network::DEFAULT.with_root(1), ADMIN_PASSWORD, "short", 32),
            Err(Exception::IllegalDataValue)
        );
        let n = write(&Network::DEFAULT.with_root(1), ADMIN_PASSWORD, "correct horse", 32).unwrap();
        let pending = *n.admin_password_pending().unwrap();
        let n = n.with_admin_hash(&pending, PasswordHash::new(b"correct horse", [1; password::SALT_BYTES], 10));
        let n = write(&n.with_session_key(Some([4; session::KEY_BYTES])), ADMIN_PASSWORD, "", 32).unwrap();
        assert_eq!((n.admin_hash(), n.session_key(), n.admin_password_pending()), (None, None, None));
        assert_eq!(n.word(co::NETWORK_SET.addr), Some(network_set::ROOT));
    }

    #[test]
    fn the_origins_that_may_frame_the_page_are_a_text_csp_takes() {
        let n = Network::DEFAULT;
        assert_eq!(n.frame_ancestors(), "'self'");
        let n = write(&n, ADMIN_FRAME, "'self' https://ha.example.com", 64).unwrap();
        assert_eq!(n.frame_ancestors(), "'self' https://ha.example.com");
        assert_eq!(n.word(co::NETWORK_SET.addr), Some(network_set::ADMIN_FRAME));
        assert_eq!(n.word(ADMIN_FRAME), Some(u16::from_be_bytes(*b"'s")));
        for bad in ["https://a; script-src *", "https://a, https://b", "https://a\r\nX: y"] {
            assert_eq!(write(&n, ADMIN_FRAME, bad, 64), Err(Exception::IllegalDataValue), "{bad}");
        }
        let mut buf = [0; 512];
        let mut w = Writer::new(&mut buf).unwrap();
        n.encode(&mut w).unwrap();
        assert_eq!(Network::from_payload(w.finish()), n);
        assert_eq!(write(&n, ADMIN_FRAME, "", 64).unwrap().frame_ancestors(), "'self'", "a reset");
    }

    #[test]
    fn the_password_never_shows_in_debug_output() {
        let n = write(&Network::DEFAULT.with_root(1), PASSWORD, "correct horse", 32).unwrap();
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
            mqtt: MqttState::Refused,
            ..Status::OFF
        };
        assert_eq!(s.word(co::MQTT_STATE.addr, 0), Some(MqttState::Refused.raw()));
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

    #[test]
    fn the_broker_is_set_on_the_network_page_stored_and_its_password_never_read() {
        let mut n = Network::DEFAULT.with_root(1);
        assert_eq!(n.mqtt(), None, "no host: MQTT off");
        n = write(&n, MQTT_HOST, "broker.lan", 32).unwrap();
        n = write(&n, MQTT_USER, "heatbus", 32).unwrap();
        n = write(&n, MQTT_PASSWORD, "s3cret", 32).unwrap();
        let mqtt = n.mqtt().unwrap();
        assert_eq!(
            (mqtt.host, mqtt.port, mqtt.user, mqtt.password, mqtt.prefix),
            ("broker.lan", 1883, "heatbus", "s3cret", "heatbus")
        );
        assert!(!format!("{n:?}").contains("s3cret") && !format!("{mqtt:?}").contains("s3cret"));
        assert_eq!(n.word(MQTT_PASSWORD), Some(0), "write-only");
        assert_eq!(n.word(MQTT_HOST), Some(u16::from_be_bytes(*b"br")));
        n = n.with_mqtt_port(8883);
        assert_eq!((n.word(co::MQTT_PORT.addr), n.mqtt().unwrap().port), (Some(8883), 8883));
        assert_eq!(write(&n, MQTT_PREFIX, "home/heating", 16).unwrap().mqtt().unwrap().prefix, "home/heating");
        for bad in ["a/+/b", "#", "/home", "home/", "with space"] {
            assert_eq!(write(&n, MQTT_PREFIX, bad, 16), Err(Exception::IllegalDataValue), "{bad}");
        }
        let bits = |n: &Network| n.word(co::NETWORK_SET.addr).unwrap();
        let mqtt_bits =
            network_set::MQTT_HOST | network_set::MQTT_PORT | network_set::MQTT_USER | network_set::MQTT_PASSWORD;
        assert_eq!(bits(&n) & mqtt_bits, mqtt_bits);

        // Stored, and read back as it was; not the root: no MQTT.
        let mut buf = [0u8; 1024];
        let mut w = Writer::new(&mut buf).unwrap();
        n.encode(&mut w).unwrap();
        let payload = w.finish();
        assert_eq!(Network::from_payload(payload), n);
        for e in read(payload).entries().unwrap() {
            assert!(Network::takes(e.tag, e.value), "it takes what it wrote: 0x{:04X}", e.tag);
        }
        assert_eq!(n.with_root(0).mqtt(), None);
        let reset = n.with_mqtt_port(u32::from(na::U16));
        assert_eq!((reset.mqtt_port_or_default(), bits(&reset) & network_set::MQTT_PORT), (1883, 0));
    }

    #[test]
    fn a_change_of_the_broker_is_as_its_registers_written() {
        fn text<const N: usize>(t: &str) -> Option<Text<N>> {
            Text::of(t)
        }
        let set = Network::DEFAULT.with_root(1);
        let change = MqttChange {
            host: text("broker.lan"),
            port: Some(9883),
            tls: Some(Switch::On),
            insecure: Some(Switch::On),
            no_commands: Some(Switch::On),
            user: text("heatbus"),
            password: text("s3cret"),
            prefix: text("home/heating"),
        };
        let page = set.with_mqtt(&change).unwrap();
        let mut bus = set.with_mqtt_port(9883).with_mqtt_tls(1).with_mqtt_tls_insecure(1).with_mqtt_no_commands(1);
        for (start, t, len) in
            [(MQTT_HOST, "broker.lan", 32), (MQTT_USER, "heatbus", 32), (MQTT_PASSWORD, "s3cret", 32)]
        {
            bus = write(&bus, start, t, len).unwrap();
        }
        assert_eq!(page, write(&bus, MQTT_PREFIX, "home/heating", 16).unwrap());
        assert_eq!(page.with_mqtt(&MqttChange::default()), Some(page), "nothing asked for, nothing changed");
        assert!(page.has_mqtt_password());
        // Back to the defaults, as if never set but for the switches.
        let none = MqttChange {
            host: text(""),
            port: Some(0),
            tls: None,
            insecure: None,
            no_commands: Some(Switch::Default),
            user: text(""),
            password: text(""),
            prefix: text(""),
        };
        assert_eq!(page.with_mqtt(&none), Some(set.with_mqtt_tls(1).with_mqtt_tls_insecure(1)));
        for bad in [
            MqttChange { prefix: text("a/#"), ..MqttChange::default() },
            MqttChange { port: Some(na::U16), ..MqttChange::default() },
        ] {
            assert_eq!(page.with_mqtt(&bad), None);
        }
    }

    #[test]
    fn why_the_broker_was_not_reached_stays_told_while_it_is_tried_again() {
        let s = Status::OFF.with_mqtt(MqttState::Connecting);
        assert_eq!(s.mqtt_failed, None, "the first try");
        let s = s.with_mqtt(MqttState::Refused);
        assert_eq!(s.mqtt_failed, Some(MqttState::Refused));
        let s = s.with_mqtt(MqttState::Connecting);
        assert_eq!((s.mqtt, s.mqtt_failed), (MqttState::Connecting, Some(MqttState::Refused)));
        for over in [MqttState::Online, MqttState::Waiting, MqttState::Off] {
            assert_eq!(s.with_mqtt(over).mqtt_failed, None);
        }
    }

    #[test]
    fn tls_is_a_setting_of_its_own_whose_default_port_is_8883() {
        let n = write(&Network::DEFAULT.with_root(1), MQTT_HOST, "broker.lan", 32).unwrap();
        let tls = n.with_mqtt_tls(1);
        assert_eq!((tls.mqtt().unwrap().tls, tls.mqtt().unwrap().port), (true, 8883));
        assert_eq!(tls.word(co::MQTT_TLS.addr), Some(1));
        assert_eq!(tls.with_mqtt_port(9883).mqtt().unwrap().port, 9883, "a port set stands");
        assert_eq!(n.mqtt().unwrap().port, 1883);
        let bits = |n: &Network| n.word(co::NETWORK_SET.addr).unwrap() & network_set::MQTT_TLS;
        // Set even to off, which is stored; a reset is not.
        let off = tls.with_mqtt_tls(0);
        assert_eq!((off.mqtt_tls, bits(&off)), (false, network_set::MQTT_TLS));
        for n in [tls, off] {
            let mut buf = [0u8; 1024];
            let mut w = Writer::new(&mut buf).unwrap();
            n.encode(&mut w).unwrap();
            assert_eq!(Network::from_payload(w.finish()), n);
        }
        let reset = tls.with_mqtt_tls(u32::from(na::U16));
        assert_eq!((reset.mqtt_tls, bits(&reset)), (false, 0));
        assert!(!Network::takes(co::MQTT_TLS.addr, &na::U16.to_be_bytes()));
    }

    #[test]
    fn commands_over_mqtt_are_taken_unless_switched_off() {
        let n = write(&Network::DEFAULT.with_root(1), MQTT_HOST, "broker.lan", 32).unwrap();
        let off = n.with_mqtt_no_commands(1);
        assert_eq!((n.mqtt().unwrap().commands, off.mqtt().unwrap().commands), (true, false));
        let set = network_set::MQTT_NO_COMMANDS;
        for (n, word) in [(off, 1), (off.with_mqtt_no_commands(0), 0)] {
            assert_eq!(n.word(co::MQTT_NO_COMMANDS.addr), Some(word));
            assert_eq!(n.word(co::NETWORK_SET.addr).unwrap() & set, set, "set, on or off");
            let mut buf = [0u8; 1024];
            let mut w = Writer::new(&mut buf).unwrap();
            n.encode(&mut w).unwrap();
            assert_eq!(Network::from_payload(w.finish()), n);
        }
        assert_eq!(off.with_mqtt_no_commands(u32::from(na::U16)), n);
        assert!(!Network::takes(co::MQTT_NO_COMMANDS.addr, &na::U16.to_be_bytes()));
    }

    #[test]
    fn an_owners_root_and_the_unchecked_switch_are_settings_and_fit_the_region() {
        let mut n = Network::DEFAULT.with_root(1).with_mqtt_tls(1);
        // Every text at its longest, and a certificate of the most bytes.
        for (start, bytes) in [(SSID, SSID_BYTES), (NTP_SERVER, NTP_BYTES), (MQTT_HOST, MQTT_BYTES)] {
            n = write(&n, start, &"x".repeat(bytes), bytes / 2).unwrap();
        }
        for (start, bytes) in [(MQTT_USER, MQTT_BYTES), (MQTT_PASSWORD, MQTT_BYTES), (PASSWORD, 63)] {
            n = write(&n, start, &"y".repeat(bytes), MQTT_BYTES / 2).unwrap();
        }
        n = write(&n, MQTT_PREFIX, &"p".repeat(PREFIX_BYTES), PREFIX_BYTES / 2).unwrap();
        assert_eq!(n.mqtt().unwrap().ca, None);
        let mut der = [0x5A_u16; ca::CA_BYTES / 2];
        der[0] = 0x3082;
        der[1] = 0x03FC; // 1020 bytes after the 4 of its header: the whole range
        for (k, chunk) in der.chunks(120).enumerate() {
            n = n.written(MQTT_CA + 120 * u16::try_from(k).unwrap(), chunk).unwrap().unwrap();
        }
        assert_eq!(n.mqtt().unwrap().ca.map(<[u8]>::len), Some(ca::CA_BYTES));
        assert_eq!(n.word(MQTT_CA), Some(0x3082), "readable: a root is public");
        n = n.with_mqtt_tls_insecure(1).with_mqtt_no_commands(1);
        assert!(n.mqtt().unwrap().insecure);
        let set = n.word(co::NETWORK_SET.addr).unwrap();
        assert_eq!(
            set & (network_set::MQTT_CA | network_set::MQTT_TLS_INSECURE),
            network_set::MQTT_CA | network_set::MQTT_TLS_INSECURE
        );
        // Stored whole in the network's 2 KiB slot, and read back.
        let mut buf = [0u8; heatbus_store::journal::Journal::<4096, 2048>::MAX_PAYLOAD];
        let mut w = Writer::new(&mut buf).unwrap();
        n.encode(&mut w).unwrap();
        let payload = w.finish();
        assert_eq!(Network::from_payload(payload), n);
        for e in read(payload).entries().unwrap() {
            assert!(Network::takes(e.tag, e.value), "it takes what it wrote: 0x{:04X}", e.tag);
        }
        // All 0 clears the certificate; the switch resets to checking.
        let cleared = n.written(MQTT_CA, &[0; 120]).unwrap().unwrap().written(MQTT_CA + 120, &[0; 120]);
        let cleared = cleared.unwrap().unwrap().written(MQTT_CA + 240, &[0; 120]).unwrap().unwrap();
        let cleared = cleared.written(MQTT_CA + 360, &[0; 120]).unwrap().unwrap().written(MQTT_CA + 480, &[0; 32]);
        let cleared = cleared.unwrap().unwrap().with_mqtt_tls_insecure(u32::from(na::U16));
        assert_eq!(cleared.mqtt().map(|m| (m.ca, m.insecure)), Some((None, false)));
        assert_eq!(
            cleared.word(co::NETWORK_SET.addr).unwrap() & (network_set::MQTT_CA | network_set::MQTT_TLS_INSECURE),
            0
        );
        assert_eq!(n.written(MQTT_CA + 500, &[0; 13]), Some(Err(Exception::IllegalDataAddress)), "past the range");
    }
}
