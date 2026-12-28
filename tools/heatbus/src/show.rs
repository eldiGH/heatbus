//! What `heatbus` prints: zones, the house, ports, devices, the
//! coordinator's state, in words rather than registers.

use std::fmt::Write as _;

use heatbus_modbus_cli::ZoneEntry;
use heatbus_registers::bits::{down_pending, error_flags, inventory_status, zone_flags};
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{
    ClockStatus, DeviceType, HttpsState, MqttState, NtpSource, PortMode, RolloutOutcome, RolloutState, SetpointSource,
    UpdateError, WifiState, ZoneControl,
};

use crate::net::{DeviceInfo, HousePage, NetworkPage, Own, PortInfo, ZonePage};
use crate::setting::{self, Setting};
use heatbus_node::config::Actuators;

/// A `fw_version` as `major.minor`.
pub fn version(v: u16) -> String {
    heatbus_registers::Release(v).to_string()
}

/// A temperature in tenths, or `–`.
fn tenths(t: Option<i16>) -> String {
    t.map_or_else(|| "–".to_owned(), |t| format!("{:.1} °C", f32::from(t) / 10.0))
}

/// Seconds as `3d 4h`, `4h 12m`, `12m 5s`, `5s`.
pub fn age(s: u64) -> String {
    let (d, h, m) = (s / 86_400, s / 3600 % 24, s / 60 % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{s}s"),
        (0, 0, _) => format!("{m}m {}s", s % 60),
        (0, _, _) => format!("{h}h {m}m"),
        _ => format!("{d}d {h}h"),
    }
}

/// A zone's state in one line: open or closed, why, the room and the
/// target, the duty.
pub fn zone_state(entry: &ZoneEntry) -> String {
    let mut out = String::from(if entry.flags & zone_flags::OPEN != 0 { "heating" } else { "idle" });
    let next = if entry.flags & zone_flags::OPEN != 0 { "closes" } else { "opens" };
    let room = entry.temperature.map_or_else(|| "–".to_owned(), |t| format!("{:.1} °C", f32::from(t) / 100.0));
    if entry.source == Some(SetpointSource::DutyCycle) {
        let _ = write!(out, ", open {} % of the time, not measured", entry.duty_pct);
        if let Some(left_s) = entry.switch_in_s {
            let _ = write!(out, "; {next} in {}", age(left_s));
        }
        return out;
    }
    let _ = write!(out, ", room {room}, target {}", tenths(entry.target));
    let source = match entry.source {
        Some(SetpointSource::Normal) => "normal",
        Some(SetpointSource::Schedule) => "the week",
        Some(SetpointSource::Hold) => "a hold",
        Some(SetpointSource::NoClock) => "normal, no clock",
        Some(SetpointSource::DutyCycle) | None => "?",
    };
    let _ = write!(out, " from {source}");
    let notes = [
        (zone_flags::HOLDING, "no reading: holding the last state"),
        (zone_flags::LOST, "no reading: safe duty"),
        (zone_flags::BOOT, "starting: open until its unit is read"),
        (zone_flags::CONDENSATION, "raised to the condensation floor"),
        (zone_flags::CONDENSATION_CAPPED, "very humid, or its humidity reading is wrong: the guard is at its limit"),
        (zone_flags::CLAMPED, "the week asks for more than its limits"),
        (zone_flags::NO_CLOCK, "the clock is not set"),
    ];
    for (bit, note) in notes {
        if entry.flags & bit != 0 {
            let _ = write!(out, "; {note}");
        }
    }
    if let Some(left_s) = entry.switch_in_s {
        let _ = match entry.flags & zone_flags::LOST {
            0 => write!(out, "; warm enough: closes in {}, as a loop opens for at least 15 min", age(left_s)),
            _ => write!(out, "; {next} in {}", age(left_s)),
        };
    }
    if entry.flags & (zone_flags::LOST | zone_flags::HOLDING) != 0 || entry.duty_pct != 100 {
        let _ = write!(out, " ({} % duty)", entry.duty_pct);
    }
    out
}

/// A zone's line in the list of zones.
pub fn zone_line(page: &ZonePage, state: Option<&ZoneEntry>) -> String {
    let setpoint = setting::find(&setting::ZONE, "setpoint").expect("a zone setting").show(page.word("setpoint"));
    // On a duty cycle its share says what a normal temperature does else.
    let on_duty = page.unit.is_here() && page.word("control") == ZoneControl::DutyCycle.raw();
    let setpoint = if on_duty { format!("duty {} %", page.word("share")) } else { setpoint };
    let place = place(page);
    let state = state.map_or_else(|| "not regulated".to_owned(), zone_state);
    format!("{:>2}  {:<20} {setpoint:<10} {place:<12} {state}", page.number, page.label())
}

/// Settings and their values, one a line, marking those at the
/// firmware's default.
pub fn settings(settings: &[Setting], words: &[u16], set: u16) -> String {
    let mut out = String::new();
    for (i, (s, &w)) in settings.iter().zip(words).enumerate() {
        let default = if set & (1 << i) == 0 { "  (default)" } else { "" };
        let _ = writeln!(out, "  {:<17} {:<16}{default:<12} {}", s.key, s.show(w), s.about);
    }
    out
}

/// The house's page.
pub fn house(page: &HousePage) -> String {
    settings(&setting::HOUSE, &page.words, page.set)
}

/// A port's line.
pub fn port(port: &PortInfo, zone_name: Option<&str>, device: Option<&DeviceInfo>) -> String {
    let mode = port.mode.map_or_else(|| "?".to_owned(), |m| co::PORT_1_MODE.display(m.raw().into()).to_string());
    let zone = match (port.zone, zone_name) {
        (Some(k), Some(name)) if !name.is_empty() => format!("zone {k} ({name})"),
        (Some(k), _) => format!("zone {k}"),
        (None, _) if port.mode == Some(PortMode::RoomUnit) => "no zone: run `heatbus map`".to_owned(),
        (None, _) => String::new(),
    };
    let found = device.map_or_else(String::new, |d| format!("  {}", device_line(d)));
    format!("port {:<2} {mode:<14} {zone}{found}", port.number)
}

/// A device's line: what it is, its firmware, how fresh.
pub fn device_line(d: &DeviceInfo) -> String {
    let kind = match d.kind {
        Some(DeviceType::RoomUnit) => "room unit".to_owned(),
        Some(DeviceType::Coordinator) if !d.name.is_empty() => format!("coordinator \"{}\"", d.name.as_str()),
        Some(DeviceType::Coordinator) => "coordinator".to_owned(),
        None => "unknown".to_owned(),
    };
    let age = d.entry.age_s.map_or_else(|| "never read".to_owned(), |s| format!("read {} ago", age(u64::from(s))));
    let stale = if d.entry.status & inventory_status::STALE != 0 { ", NOT ANSWERING" } else { "" };
    let safe_mode = if d.error_flags & error_flags::SAFE_MODE != 0 { ", SAFE MODE: it kept crashing" } else { "" };
    format!("{kind}, firmware {}, {age}{stale}{safe_mode}", version(d.fw_version))
}

/// The coordinator's own state.
pub fn own(own: &Own, local: &str) -> String {
    let [_, _, fw, up_hi, up_lo, _, uplink] = own.header;
    let mut out = format!(
        "coordinator, firmware {}, up {}",
        version(fw),
        age(u64::from(u32::from(up_hi) << 16 | u32::from(up_lo)))
    );
    if uplink != 0 {
        let _ = write!(out, ", parent on port {uplink}");
    }
    let clock = match ClockStatus::from_raw(own.clock.1) {
        Some(ClockStatus::Unset) | None => "not set: `heatbus clock --set`".to_owned(),
        Some(ClockStatus::Rtc) => format!("{local} (from its RTC)"),
        Some(ClockStatus::Memory) => format!("{local} (no RTC: lost at a power cut)"),
    };
    let _ = write!(out, "\nclock: {clock}");
    let [flags, count, ..] = own.errors;
    let problems = [
        (error_flags::SAFE_MODE, "SAFE MODE, as it kept crashing: on defaults, takes only an update or a restart"),
        (error_flags::NVM_FAULT, "saving to flash fails"),
        (error_flags::BUS_ERRORS, "malformed frames from the parent"),
        (error_flags::PORT_LINK, "a device on a port does not answer"),
        (error_flags::PORT_INCOMPATIBLE, "a device on a port cannot be used"),
    ];
    let now: Vec<_> = problems.iter().filter(|(b, _)| flags & b != 0).map(|(_, p)| *p).collect();
    let _ = write!(
        out,
        "\nproblems: {}{}",
        if now.is_empty() { "none".to_owned() } else { now.join("; ") },
        if count > 0 { format!(" ({count} since start)") } else { String::new() }
    );
    let _ = write!(out, "\nupdates: {}", rollout(&own.rollout));
    out
}

/// The root's network in words.
pub fn network(page: &NetworkPage) -> String {
    let given = |text: &str, default: &str| {
        if text.is_empty() { default.to_owned() } else { format!("{text:?}") }
    };
    let mut out = format!("root:     {}\n", if page.root { "yes" } else { "no" });
    let _ = writeln!(
        out,
        "wifi:     {}, {}",
        given(&page.ssid, "none"),
        if page.has_password() { "password set" } else { "no password (open)" }
    );
    let ntp = given(&page.ntp_server, "the DHCP server's, else pool.ntp.org");
    let _ = writeln!(out, "ntp:      {ntp}");
    let state = match page.wifi {
        Some(WifiState::Off) => "off".to_owned(),
        Some(WifiState::NoChip) => "this board has no Wi-Fi chip".to_owned(),
        Some(WifiState::Joining) => "joining".to_owned(),
        Some(WifiState::Online) => {
            let address = page.address.map_or_else(|| "no address".to_owned(), |a| a.to_string());
            let rssi = page.rssi_dbm.map_or_else(String::new, |r| format!(", signal {r} dBm"));
            format!("online at {address}{rssi}")
        }
        Some(WifiState::Failed) => "could not join; trying again every 30 s".to_owned(),
        Some(WifiState::NotFound) => {
            "no network of that name in range on 2.4 GHz (the chip has no 5 GHz); trying again every 30 s".to_owned()
        }
        Some(WifiState::WrongPassword) => {
            "the network refused the password (`--password` sets it again); trying again every 30 s".to_owned()
        }
        None => "?".to_owned(),
    };
    let _ = writeln!(out, "state:    {state}");
    let server = page.ntp_used.map(|(source, address)| {
        let from = match source {
            NtpSource::Setting => "the `ntp` setting",
            NtpSource::Dhcp => "advertised by DHCP",
            NtpSource::Default | NtpSource::None => "the default, as DHCP advertises none",
        };
        format!("{address} ({from})")
    });
    match (page.ntp_age_s, server) {
        (Some(s), Some(server)) => {
            let _ = writeln!(out, "time:     set by NTP {} ago, from {server}", age(u64::from(s)));
        }
        (None, Some(server)) => {
            let _ = writeln!(out, "time:     not set by NTP yet; asked {server}");
        }
        (Some(s), None) => {
            let _ = writeln!(out, "time:     set by NTP {} ago", age(u64::from(s)));
        }
        (None, None) => {}
    }
    if page.mqtt_host.is_empty() {
        let _ = writeln!(out, "mqtt:     off");
    } else {
        let port = page.mqtt_port_in_use();
        let tls = if page.mqtt_tls { " over TLS" } else { "" };
        let user = if page.mqtt_user.is_empty() {
            "no user".to_owned()
        } else {
            let password = if page.has_mqtt_password() { "password set" } else { "no password" };
            format!("user {:?}, {password}", page.mqtt_user)
        };
        let prefix = if page.mqtt_prefix.is_empty() { "heatbus" } else { &page.mqtt_prefix };
        let _ = writeln!(out, "mqtt:     {}:{port}{tls}, {user}, topics under {prefix}/", page.mqtt_host);
        if page.mqtt_tls && page.mqtt_tls_insecure {
            let _ = writeln!(
                out,
                "          the broker's certificate is NOT checked: encrypted, but any server may pose as it"
            );
        }
        if page.mqtt_no_commands {
            let _ = writeln!(out, "          no commands taken: the root only publishes");
        }
        if !page.mqtt_ca.is_empty() {
            let _ = writeln!(out, "          trusting your root, SHA-256 {}", crate::cert::fingerprint(&page.mqtt_ca));
        }
        let state = match page.mqtt {
            Some(MqttState::Off) => "off: not the root",
            Some(MqttState::Waiting) if page.mqtt_tls => "waiting for the network and the time (TLS needs it)",
            Some(MqttState::Waiting) => "waiting for the network",
            Some(MqttState::Connecting) => "connecting",
            Some(MqttState::Online) => "online",
            Some(MqttState::Unreachable) => "no broker answers at that host and port; trying again every 10 s",
            Some(MqttState::Refused) => {
                "the broker refused the user or password (`--mqtt-password` sets it again); trying again every 60 s"
            }
            Some(MqttState::TlsFailed) => {
                "TLS failed: the broker's certificate was refused, or it speaks no TLS 1.3 the root does (the \
                 coordinator's log says which); trying again every 60 s"
            }
            None => "?",
        };
        let _ = writeln!(out, "          {state}");
    }
    admin(page, &mut out);
    out
}

/// The admin page's lines of [`network`], on a release that has one.
fn admin(page: &NetworkPage, out: &mut String) {
    if let Some(https) = page.https {
        let address = page.address.map_or_else(|| "its address".to_owned(), |a| a.to_string());
        let state = match https {
            HttpsState::Off => "off: not the root".to_owned(),
            HttpsState::Starting => "making its certificate".to_owned(),
            HttpsState::Serving => format!("https://{address}/ (http:// redirects there)"),
            HttpsState::Failed => "could not make its certificate (the coordinator's log says why)".to_owned(),
        };
        let _ = writeln!(out, "admin:    {state}");
        if let Some(fingerprint) = &page.fingerprint {
            let _ = writeln!(out, "          certificate SHA-256 {}", crate::cert::fingerprint_of(fingerprint));
        }
        let frame = if page.admin_frame.is_empty() { "only the page itself" } else { &page.admin_frame };
        let _ = writeln!(out, "          may be framed by {frame}");
        let login = if page.has_admin_password() {
            "password set"
        } else {
            "no password: nobody can log in (heatbus network --admin-password)"
        };
        let _ = writeln!(out, "          {login}");
    }
}

/// The rollout page in words.
pub fn rollout(page: &[u16; 11]) -> String {
    let [state, ver, _retired, outcome, dev_hi, dev_lo, progress, paused, _retry, go, error] = *page;
    let release = version(ver);
    let device = heatbus_protocol::path::Path::from_raw(u32::from(dev_hi) << 16 | u32::from(dev_lo))
        .map_or_else(|_| "?".to_owned(), |p| p.to_string());
    let mut out = match RolloutState::from_raw(state) {
        Some(RolloutState::None) => "carries no release for the devices below".to_owned(),
        Some(RolloutState::Done) if outcome == RolloutOutcome::Confirmed.raw() => {
            format!("every device on its ports runs {release}")
        }
        Some(RolloutState::Done) => format!("done with {release}"),
        Some(RolloutState::Holding) => {
            format!("{device} holds {release}, and boots it once the root has confirmed {release} itself")
        }
        Some(RolloutState::Settling) => format!("{device} booted {release}; waiting to see it run"),
        Some(RolloutState::Sending) => format!("sending {release} to {device}: {progress} %"),
        Some(RolloutState::Paused) => format!("paused, holding {release}: `heatbus rollout resume`"),
        Some(RolloutState::Halted) => format!(
            "halted: a device failed {release}, so nothing more is offered or booted; \
             `heatbus rollout retry` offers it again"
        ),
        None => format!("state {state}"),
    };
    let last = match RolloutOutcome::from_raw(outcome) {
        Some(RolloutOutcome::Confirmed) => "confirmed it",
        Some(RolloutOutcome::RolledBack) => "rolled back",
        Some(RolloutOutcome::Failed) => "failed to take it",
        Some(RolloutOutcome::Current | RolloutOutcome::None) | None => "",
    };
    if !last.is_empty() {
        let why = UpdateError::from_raw(error).map_or("", trial_failure);
        let why = if why.is_empty() { String::new() } else { format!(": {why}") };
        let _ = write!(out, " (last: {device} {last}{why})");
    }
    if paused == 1 && RolloutState::from_raw(state) != Some(RolloutState::Paused) {
        out += ", paused";
    }
    if go != 0 {
        let _ = write!(out, "; the parent lets {} boot", version(go));
    }
    out
}

/// Why a device failed an image, in words; empty where it did not say.
const fn trial_failure(error: UpdateError) -> &'static str {
    match error {
        UpdateError::None => "",
        UpdateError::Flash => "its flash refused the image",
        UpdateError::Hash => "the image arrived damaged",
        UpdateError::TrialNotAnswered => "the new image never answered its parent",
        UpdateError::TrialPort => "the new image's port stopped",
        UpdateError::TrialLineBusy => "the new image's line to its parent was never quiet",
        UpdateError::TrialRefused => "its boot ROM refused to confirm the new image",
        UpdateError::TrialReset => "the new image restarted during its trial",
        UpdateError::Signature => "the image is not signed with the release key",
        UpdateError::CutOff => {
            "it stopped answering during the transfer, which goes on at most ten minutes after it answers again"
        }
        UpdateError::Silent => "it has not answered since it restarted into the new image",
        UpdateError::Refused => "it refused the image",
        UpdateError::TrialLost => "it did not say why; perhaps it lost power during the trial",
        UpdateError::OnTrial => "it still tries an earlier image; it gets this one after that",
    }
}

/// A zone's page in full; `follows` is the name of the shared week whose
/// shape its week is.
pub fn zone(page: &ZonePage, state: Option<&ZoneEntry>, week: &str, follows: Option<&str>) -> String {
    let mut out = format!("zone {}: {}\n", page.number, if page.name.is_empty() { "(no name)" } else { &page.name });
    let learnt = if page.unit_set { "" } else { " (default: taken from below)" };
    let _ = writeln!(out, "  room unit         {}{learnt}", place(page));
    if let Some(state) = state {
        let _ = writeln!(out, "  now               {}", zone_state(state));
    }
    out += &settings(&setting::ZONE, &page.words, page.set);
    let given = if page.actuators_given() { "" } else { "  (default: taken from below)" };
    let _ = writeln!(out, "  {:<17} {}{given}", "actuators", actuators(&page.actuators));
    if !page.actuators.is_none() {
        let _ = writeln!(out, "  {:<17} {}", "lengths", lengths(&page.actuators));
    }
    let week = if week.is_empty() { "  (Normal alone, all week)\n".to_owned() } else { indent(week) };
    let shared = follows.map(|name| format!(", the shared week {name:?}")).unwrap_or_default();
    let _ = write!(out, "  week{shared}:\n{week}");
    out
}

/// Where a zone's actuators are: "channels 0, 2 here (2 normally closed)".
pub fn actuators(a: &Actuators) -> String {
    if a.is_none() {
        return "none".to_owned();
    }
    let board = if a.board.is_here() { "here".to_owned() } else { format!("of the coordinator at {}", a.board) };
    let own =
        |mask, words| if mask == 0 { String::new() } else { format!(" ({} {words})", setting::channel_list(mask)) };
    let (nc, no) = (own(a.nc, "normally closed"), own(a.no, "normally open"));
    format!("channels {} {board}{nc}{no}", setting::channel_list(a.channels))
}

/// How long the loops on `a`'s channels are, and together: "0: 42.5 m, 2:
/// 20.0 m; 62.5 m together"; a total that lacks a channel's says so.
fn lengths(a: &Actuators) -> String {
    let known = a.lengths_dm.iter().enumerate().filter(|&(_, &length)| length > 0);
    let unknown = known.fold(a.channels, |mask, (ch, _)| mask & !(1 << ch));
    let known = setting::length_list(&a.lengths_dm);
    if known.is_empty() {
        return "not known".to_owned();
    }
    let together = setting::length(a.length_dm());
    match unknown {
        0 => format!("{known}; {together} together"),
        _ => format!("{known}; {together} without {}, not known", setting::channel_list(unknown)),
    }
}

/// An actuator channel's line: its number, its zone, its actuators' type
/// and, where known, its loop's length.
pub fn channel(number: u16, page: Option<&ZonePage>, actuator: &str) -> String {
    let zone = page.map_or_else(
        || "unfed".to_owned(),
        |z| {
            if z.name.is_empty() { format!("zone {}", z.number) } else { format!("zone {} {}", z.number, z.name) }
        },
    );
    let length = page.and_then(|z| z.actuators.lengths_dm.get(usize::from(number))).filter(|&&length| length > 0);
    let length = length.map_or_else(String::new, |&length| format!(", {}", setting::length(length)));
    format!("channel {number:<2} {zone:<28} {actuator}{length}")
}

/// Where a zone's room unit is: its path, as `status` lists devices.
fn place(page: &ZonePage) -> String {
    if page.unit.is_here() { "no room unit".to_owned() } else { format!("at {}", page.unit) }
}

fn indent(text: &str) -> String {
    text.lines().fold(String::new(), |mut out, l| {
        let _ = writeln!(out, "    {l}");
        out
    })
}

/// `down_pending`'s bits as words: "house, zones".
pub fn down(bits: u16) -> String {
    let names = down_pending::DEF.bits.iter().filter(|b| bits & 1 << b.bit != 0).map(|b| b.name);
    names.collect::<Vec<_>>().join(", ")
}

/// How far a change got once nothing is on its way down any more:
/// `down_pending` does not wait for a device that does not answer, so each
/// such one is named.
pub fn reached(devices: &[DeviceInfo]) -> String {
    let stale = devices.iter().filter(|d| d.entry.status & inventory_status::STALE != 0);
    let paths = stale.map(|d| d.entry.path.to_string()).collect::<Vec<_>>();
    match paths.len() {
        0 => "everywhere".to_owned(),
        1 => format!("everywhere but {}, not answering: it gets it once it is back", paths[0]),
        _ => format!("everywhere but {}, not answering: they get it once they are back", paths.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use heatbus_modbus_cli::Entry;
    use heatbus_node::name::Name;
    use heatbus_protocol::path::Path;

    use super::*;

    fn device(path: Path, status: u16) -> DeviceInfo {
        let entry = Entry { path, status, age_s: Some(1) };
        DeviceInfo { entry, kind: Some(DeviceType::RoomUnit), fw_version: 1, error_flags: 0, name: Name::EMPTY }
    }

    #[test]
    fn a_change_is_not_everywhere_while_a_device_does_not_answer() {
        let there = device(Path::from_hops(&[2]).unwrap(), 0);
        let gone = device(Path::from_hops(&[1]).unwrap(), inventory_status::STALE);
        assert_eq!(reached(&[there]), "everywhere");
        assert_eq!(reached(&[there, gone]), "everywhere but [1], not answering: it gets it once it is back");
    }
}
