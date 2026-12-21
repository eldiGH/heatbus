//! The simulated root's Wi-Fi, as its firmware's task drives the chip: it
//! joins the network the root names (`heatbus_node::network::trial`), a
//! few seconds a try, and tells the root how it went. The networks around
//! are [`HOME`], which it starts on, [`GARDEN`], which a page reaches as
//! well, and [`FAR`], which can be joined but where no page is, so the
//! root comes back; every one with the password [`PASSWORD`]. A search
//! ([`Air::step`]) finds them, a neighbour's, and an open one ([`CAFE`],
//! reached too); every second one misses the last two and hears [`HOME`]
//! best, as on the bench the weak ones come and go. While the root is on
//! none a page reaches, its server drops every connection
//! ([`Air::reachable`]).

use heatbus_node::coordinator::Coordinator;
use heatbus_node::network::nearby::List;
use heatbus_node::network::{Status, Wifi};
use heatbus_node::text::Text;
use heatbus_registers::enums::{NtpSource, WifiState};

/// The network the house starts on.
pub const HOME: &str = "Home";
/// Another, a page there too.
pub const GARDEN: &str = "Garden";
/// Another, no page there.
pub const FAR: &str = "Far";
/// An open one, a page there too.
pub const CAFE: &str = "Café, open";
/// Every other network's password.
pub const PASSWORD: &str = "simulated";

/// How long a join takes, and the wait after one that failed, ms.
const JOIN_MS: u64 = 3_000;
const RETRY_MS: u64 = 30_000;
/// How long a search takes, ms.
const SCAN_MS: u64 = 2_000;

/// The network `ssid`, with [`PASSWORD`].
pub fn network(ssid: &str) -> Wifi {
    Text::of(ssid).zip(Text::of(PASSWORD)).and_then(|(s, p)| Wifi::of(s, p)).expect("a short name and password")
}

/// Where the root's Wi-Fi stands.
pub struct Air {
    /// The network it joins or is on, and when the join is done.
    on: Option<(Wifi, u64)>,
    state: WifiState,
    /// When a search under way ends.
    scan_ms: Option<u64>,
}

impl Air {
    /// On [`HOME`] since long.
    pub fn home() -> Air {
        Air { on: Some((network(HOME), 0)), state: WifiState::Online, scan_ms: None }
    }

    /// Whether a page reaches the root.
    pub fn reachable(&self) -> bool {
        self.state == WifiState::Online && self.on.is_some_and(|(wifi, _)| wifi.ssid.as_str() != FAR)
    }

    /// Every step at `now_ms`: join what `root` is to be on, and tell it.
    pub fn step(&mut self, root: &mut Coordinator, now_ms: u64) {
        let wanted = root.wifi(now_ms);
        if self.on.map(|(wifi, _)| wifi) != wanted {
            self.on = wanted.map(|wifi| (wifi, now_ms + JOIN_MS));
            self.state = if wanted.is_some() { WifiState::Joining } else { WifiState::Off };
        }
        if let Some((wifi, done_ms)) = self.on
            && now_ms >= done_ms
        {
            self.state = match wifi.ssid.as_str() {
                CAFE if wifi.password.is_empty() => WifiState::Online,
                HOME | GARDEN | FAR if wifi == network(wifi.ssid.as_str()) => WifiState::Online,
                HOME | GARDEN | FAR | CAFE => WifiState::WrongPassword,
                _ => WifiState::NotFound,
            };
            if self.state == WifiState::Online {
                root.wifi_told(&wifi, Ok(()), now_ms);
            } else {
                root.wifi_told(&wifi, Err(self.state), now_ms);
                self.on = Some((wifi, now_ms + RETRY_MS + JOIN_MS));
            }
        }
        if root.wifi_nearby_mut().due() {
            self.scan_ms = Some(now_ms + SCAN_MS);
        }
        if self.scan_ms.is_some_and(|at| now_ms >= at) {
            self.scan_ms = None;
            let mut list = List::EMPTY;
            let whole = root.wifi_nearby().scans().is_multiple_of(2);
            let home = if whole { -61 } else { -45 };
            for (ssid, rssi, open) in [(FAR, -83, false), (HOME, -74, false), (HOME, home, false), (GARDEN, -48, false)]
            {
                list.add(ssid.as_bytes(), rssi, open);
            }
            if whole {
                list.add(CAFE.as_bytes(), -70, true);
                list.add("The neighbour\"s".as_bytes(), -88, false);
            }
            root.wifi_nearby_mut().found(list);
        }
        let online = self.state == WifiState::Online;
        let ntp = root.config().network.ntp_setting().map_or(NtpSource::Dhcp, |_| NtpSource::Setting);
        root.set_network_status(Status {
            wifi: self.state,
            rssi_dbm: online.then_some(-61),
            address: online.then_some([192, 0, 2, 20]),
            ntp_synced_ms: Some(0),
            ntp_server: Some((ntp, [192, 0, 2, 1])),
            ..*root.network_status()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_node::config::Config;
    use heatbus_node::network::trial::{Outcome, TRIAL_MS};

    /// The root after `wifi` was tried from 0 to `until_ms`.
    fn tried(wifi: Wifi, until_ms: u64) -> (Air, Coordinator) {
        let mut config = Config::DEFAULT;
        config.network = config.network.with_root(1).with_wifi(network(HOME));
        let (mut air, mut root) = (Air::home(), Coordinator::new(&crate::house::BOARD, config));
        air.step(&mut root, 0);
        assert!(air.reachable());
        assert!(root.try_wifi(wifi, 0));
        for now in (0..=until_ms).step_by(10) {
            air.step(&mut root, now);
        }
        (air, root)
    }

    #[test]
    fn a_page_reaches_the_root_on_the_next_network_and_keeps_it() {
        let (air, mut root) = tried(network(GARDEN), 6_000);
        assert!(air.reachable() && root.wifi_reached(6_000));
        assert_eq!(root.config().network.wifi(), Some(network(GARDEN)));
    }

    #[test]
    fn a_search_finds_the_networks_and_an_open_one_is_joined() {
        let (mut air, mut root) = tried(Wifi::of(Text::of(CAFE).unwrap(), Text::EMPTY).unwrap(), 6_000);
        assert!(air.reachable() && root.wifi_reached(6_000));
        root.wifi_nearby_mut().ask();
        air.step(&mut root, 7_000);
        air.step(&mut root, 9_000);
        let names: Vec<&str> = root.wifi_nearby().list().iter().map(|f| f.ssid.as_str()).collect();
        assert_eq!(names, [GARDEN, HOME, CAFE, FAR, "The neighbour\"s"]);
    }

    #[test]
    fn the_root_is_back_from_every_wrong_network() {
        let wrong = Wifi { password: Text::of("not this one").unwrap(), ..network(GARDEN) };
        for (wifi, until_ms, outcome) in [
            (network(FAR), TRIAL_MS + 10_000, Outcome::NotReached),
            (wrong, 45_000, Outcome::WrongPassword),
            (network("Nowhere"), 45_000, Outcome::NotFound),
        ] {
            let (air, mut root) = tried(wifi, until_ms);
            assert_eq!(root.wifi_trial().last().map(|(_, outcome)| outcome), Some(outcome));
            assert!(air.reachable(), "back on the old one");
            assert_eq!(root.wifi(until_ms), Some(network(HOME)));
        }
    }
}
