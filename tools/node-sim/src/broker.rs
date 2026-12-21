//! The simulated root's link to its MQTT broker, as its firmware's task
//! keeps it (`firmware/coordinator/src/mqtt.rs`): only where it stands,
//! nothing is published. The one broker is [`HOST`], which the house starts
//! on: on 1883 as it is, on 8883 over TLS, its certificate from a CA of the
//! owner's own, so it is taken only with a root of theirs set or the check
//! off. It takes the user [`USER`] with [`PASSWORD`], or nobody else; any other host
//! does not answer.

use heatbus_node::coordinator::Coordinator;
use heatbus_node::network::{Mqtt, MqttChange, Network};
use heatbus_node::text::Text;
use heatbus_registers::enums::MqttState;

/// The broker's host.
pub const HOST: &str = "broker.local";
/// The user it takes.
pub const USER: &str = "heatbus";
/// The user's password.
pub const PASSWORD: &str = "simulated";

/// How long a connection takes, ms.
const CONNECT_MS: u64 = 1_500;
/// The wait after a try that failed, ms; the firmware waits a minute after a
/// refusal.
const RETRY_MS: u64 = 10_000;

/// `network` with the broker the house starts on.
pub fn set(network: Network) -> Network {
    let change = MqttChange {
        host: Text::of(HOST),
        user: Text::of(USER),
        password: Text::of(PASSWORD),
        ..MqttChange::default()
    };
    network.with_mqtt(&change).expect("a broker's settings")
}

/// How a connection to `broker` ends.
fn answer(broker: &Mqtt<'_>) -> MqttState {
    if broker.host != HOST || broker.port != if broker.tls { 8883 } else { 1883 } {
        MqttState::Unreachable
    } else if broker.tls && !broker.insecure && broker.ca.is_none() {
        MqttState::TlsFailed
    } else if (broker.user, broker.password) != (USER, PASSWORD) {
        MqttState::Refused
    } else {
        MqttState::Online
    }
}

/// Where the root's link stands.
pub struct Link {
    /// The settings it goes by.
    settings: Option<Network>,
    /// When the state changes next.
    next_ms: u64,
}

impl Link {
    /// Nothing tried yet.
    pub const NEW: Link = Link { settings: None, next_ms: 0 };

    /// Every step at `now_ms`: connect as `root`'s settings say, and tell it.
    pub fn step(&mut self, root: &mut Coordinator, now_ms: u64) {
        let network = root.config().network;
        let status = *root.network_status();
        let tell = |root: &mut Coordinator, state| root.set_network_status(status.with_mqtt(state));
        let Some(broker) = network.mqtt() else {
            self.settings = None;
            return tell(root, MqttState::Off);
        };
        if status.address.is_none() {
            self.settings = None;
            return tell(root, MqttState::Waiting);
        }
        let new = self.settings.as_ref().and_then(Network::mqtt) != Some(broker);
        if !new && now_ms < self.next_ms {
            return;
        }
        if new || (status.mqtt != MqttState::Connecting && status.mqtt != MqttState::Online) {
            self.settings = Some(network);
            self.next_ms = now_ms + CONNECT_MS;
            tell(root, MqttState::Connecting);
        } else if status.mqtt == MqttState::Connecting {
            self.next_ms = now_ms + RETRY_MS;
            tell(root, answer(&broker));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::house::House;
    use heatbus_node::network::Switch;

    /// Where the house's link stands 3 s after `change`.
    fn after(house: &mut House, now_ms: &mut u64, change: &MqttChange) -> (MqttState, Option<MqttState>) {
        assert!(house.root.set_mqtt(change));
        for _ in 0..30 {
            *now_ms += 100;
            house.step(*now_ms);
        }
        let status = house.root.network_status();
        (status.mqtt, status.mqtt_failed)
    }

    #[test]
    fn the_house_is_online_and_says_why_where_it_is_not() {
        let (mut house, mut now) = (House::at(1, 0), 0);
        let none = MqttChange::default();
        assert_eq!(after(&mut house, &mut now, &none), (MqttState::Online, None));
        let failed = |why| (why, Some(why));
        let wrong = MqttChange { password: Text::of("wrong"), ..none };
        assert_eq!(after(&mut house, &mut now, &wrong), failed(MqttState::Refused));
        let right = MqttChange { password: Text::of(PASSWORD), tls: Some(Switch::On), ..none };
        assert_eq!(after(&mut house, &mut now, &right), failed(MqttState::TlsFailed));
        let unchecked = MqttChange { insecure: Some(Switch::On), ..none };
        assert_eq!(after(&mut house, &mut now, &unchecked), (MqttState::Online, None));
        let elsewhere = MqttChange { host: Text::of("192.0.2.9"), ..none };
        assert_eq!(after(&mut house, &mut now, &elsewhere), failed(MqttState::Unreachable));
        for _ in 0..90 {
            now += 100;
            house.step(now);
        }
        let status = house.root.network_status();
        assert_eq!((status.mqtt, status.mqtt_failed), (MqttState::Connecting, Some(MqttState::Unreachable)));
        let off = MqttChange { host: Text::of(""), ..none };
        assert_eq!(after(&mut house, &mut now, &off), (MqttState::Off, None));
    }
}
