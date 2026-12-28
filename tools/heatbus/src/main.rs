//! `heatbus`: the heatbus network in human terms, from a PC on the bus.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use heatbus::backup::{self, Backup, Taken};
use heatbus::cert;
use heatbus::net::{Network, split_unit};
use heatbus::setting;
use heatbus::show;
use heatbus_modbus_cli::{Master, clock_offset, set_clock, week};
use heatbus_node::clock::UNIX_2000_S;
use heatbus_node::config::{Actuators, House, PORTS, Ports, Zone};
use heatbus_node::network as node_network;
use heatbus_node::outputs::{TEST_MAX_S, Tested, ValveTest};
use heatbus_protocol::path::Path;
use heatbus_registers::bits::error_flags;
use heatbus_registers::enums::{ActuatorType, Feed, PortMode, RolloutState, SetpointCommand, Valve};
use heatbus_registers::{DEFAULT_UNIT_ID, coordinator as co};
use heatbus_serial::Port;

/// The heatbus network in human terms: zones by name, the house's
/// settings, ports, weeks, updates and backups, through the coordinator a
/// USB ↔ RS-485 adapter is plugged into (usually the root's free port).
#[derive(Parser)]
#[command(version, after_help = EXAMPLES)]
struct Args {
    /// The adapter's serial port.
    #[arg(long, short, default_value = "/dev/ttyUSB0", global = true)]
    device: String,
    /// Baud rate.
    #[arg(long, default_value_t = 9600, global = true)]
    baud: u32,
    /// Modbus unit id of the coordinator.
    #[arg(long, default_value_t = DEFAULT_UNIT_ID, global = true)]
    unit: u8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// The coordinator, its clock, its problems and updates, and every
    /// device below it.
    Status,
    /// The zones in use: those a port maps or that are regulated; with
    /// --all, every zone with a name or a setting too (reads all 48).
    Zones {
        #[arg(long)]
        all: bool,
    },
    /// Show a zone, by number or name; or change its settings, as
    /// KEY=VALUE (`heatbus zone --help` lists them).
    #[command(after_help = zone_help())]
    Zone {
        zone: String,
        #[arg(value_name = "KEY=VALUE")]
        changes: Vec<String>,
    },
    /// Name a zone (up to 24 bytes; "" clears the name).
    Name { zone: String, name: String },
    /// What a coordinator is called: the one at the port, or the one at
    /// COORDINATOR below it (2, or 2,1). The one at the port keeps the name
    /// for that place in the tree and passes it down, so a board replaced
    /// there gets it.
    Coordinator {
        coordinator: Option<Path>,
        /// Call it NAME (up to 24 bytes; "" clears the name).
        #[arg(long)]
        name: Option<String>,
    },
    /// Set a zone's temperature for good, as HA and the ring at the wall
    /// do: the temperature of the level in force, its normal temperature
    /// or that of the level its week names for this half hour.
    Set { zone: String, temperature: String },
    /// Hold a zone at a temperature for a while: `hold salon 23 2h`,
    /// `hold salon 16 3d`.
    Hold { zone: String, temperature: String, length: String },
    /// End a zone's hold.
    Resume { zone: String },
    /// Show a zone's levels and its week, or write them from FILE: a line a
    /// level, "level 1 21.0", then a line per group of days, each a range
    /// and its level, "mon-fri 06:30-08:00 1  22:00-06:30 2"; the rest of
    /// the week is Normal's, the zone's `setpoint`.
    Schedule { zone: String, file: Option<PathBuf> },
    /// Show the house's settings, or change them as KEY=VALUE
    /// (`heatbus house --help` lists them).
    #[command(after_help = house_help())]
    House {
        #[arg(value_name = "KEY=VALUE")]
        changes: Vec<String>,
    },
    /// What each actuator channel drives: the coordinator at the port's,
    /// or those of the coordinator at COORDINATOR below (2, or 2,1), from
    /// the zones' actuators. `zone NAME board=… channels=…` sets them.
    Channels {
        coordinator: Option<Path>,
        /// Set the minimum open pipe length on that coordinator's
        /// manifold (§10.6): metres of loop kept open, the longest
        /// zones first; 0 for none, `default` to reset.
        #[arg(long, value_name = "METRES")]
        min_open: Option<String>,
        /// Open or close valves by hand, whatever their rooms need, to see
        /// which they are: one channel (`3=open`, `3=closed`), or all the
        /// loops of a zone by its name (`Bathroom=open`), on whichever
        /// coordinator they are; `end` ends it. One test a coordinator, and
        /// it ends by itself.
        #[arg(long, value_name = "CHANNEL|ZONE=open|closed", value_parser = valve_test)]
        test: Option<Test>,
        /// For how many minutes, up to 8 h.
        #[arg(long = "for", value_name = "MINUTES", default_value_t = 10, requires = "test",
              value_parser = clap::value_parser!(u32).range(1..=i64::from(TEST_MAX_S / 60)))]
        minutes: u32,
    },
    /// A coordinator's ports: what each does, its zone, what is on it. The
    /// one at the port, or the one at COORDINATOR below it (2, or 2,1).
    Ports {
        coordinator: Option<Path>,
        /// Set what a port does: its number and `unconfigured`,
        /// `room_unit`, `uplink_master`, `uplink_slave` or `actuator_out`, as
        /// far as the board has it. Any number of them.
        #[arg(long, value_name = "PORT=MODE", value_parser = port_mode)]
        set: Vec<(u16, PortMode)>,
    },
    /// What the room unit at UNIT adds to its sensors' readings, or change
    /// it as KEY=VALUE (`heatbus unit --help` lists them): kept by the unit
    /// itself. UNIT is its path as `status` lists it.
    #[command(after_help = unit_help())]
    Unit {
        #[arg(value_name = "UNIT")]
        room_unit: Path,
        #[arg(value_name = "KEY=VALUE", allow_hyphen_values = true)]
        changes: Vec<String>,
    },
    /// Restart the device at DEVICE, a coordinator or a room unit, by its
    /// path as `status` lists it (2, or 2,1), and wait until it is back;
    /// without DEVICE, the coordinator at the port.
    Restart {
        #[arg(value_name = "DEVICE")]
        at: Option<Path>,
    },
    /// Say which zone the room unit at UNIT is in (a number or a name), or
    /// `none`. UNIT is its path as `status` lists it: 1 for port 1 of the
    /// coordinator at the port, 2,1 for port 1 of the coordinator on its
    /// port 2. Below, it waits until that coordinator holds it.
    Map {
        #[arg(value_name = "UNIT")]
        room_unit: Path,
        zone: String,
    },
    /// The root's connection to your home network: it joins an existing
    /// 2.4 GHz Wi-Fi as a client, as a phone would, takes an address by
    /// DHCP and the time by NTP. It creates no network of its own. Show
    /// it, or change it as KEY=VALUE (`heatbus network --help` lists them).
    #[command(after_help = network_help())]
    Network(NetworkArgs),
    /// Updates of the devices below: show, `pause`, `resume`, `retry`
    /// after a device failed the image and halted the rollout, or `wait`
    /// until the devices on this coordinator's ports run its release
    /// (devices further down follow by themselves: `heatbus status`).
    Rollout { action: Option<RolloutAction> },
    /// The coordinator's clock against the PC's; --set sets it first.
    Clock {
        #[arg(long)]
        set: bool,
    },
    /// Save the house's configuration to FILE (TOML): the house, each
    /// zone's settings, name and week, and the ports.
    Backup { file: PathBuf },
    /// Make the coordinator hold what FILE says: what it lists is written,
    /// what is set but missing from it is reset, but for the ports' modes.
    Restore { file: PathBuf },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum RolloutAction {
    Pause,
    Resume,
    Retry,
    Wait,
}

/// How long `rollout wait` waits: several times a release's way to a
/// child coordinator at 115200 baud.
const ROLLOUT_WAIT: Duration = Duration::from_mins(20);

/// How long `rollout wait` takes `none` for "not started": a coordinator
/// just restarted finds the devices on its ports within seconds, and only
/// then carries a rollout for them.
const ROLLOUT_NONE_GRACE: Duration = Duration::from_mins(1);

/// Show the rollout as it changes, until it is done; an error where it
/// halted, is paused, or took longer than [`ROLLOUT_WAIT`]. The page is
/// done only once every port's device was seen running the release (a
/// device whose version is not known yet reads `settling`), and `none`
/// ends the wait only after [`ROLLOUT_NONE_GRACE`].
fn wait_for_rollout(net: &mut Network) -> Result<()> {
    let started = Instant::now();
    let mut shown = String::new();
    loop {
        let own = net.own()?;
        let page = own.rollout;
        let line = show::rollout(&page);
        if line != shown {
            println!("{line}");
            shown = line;
        }
        match RolloutState::from_raw(page[0]) {
            Some(RolloutState::Done) => {
                // Done counts a device unknown for two minutes as gone
                // (`rollout::UNKNOWN_MS`): say that one did not take it.
                if own.errors[0] & error_flags::PORT_LINK != 0 {
                    println!("a device on its ports does not answer and did not take it: see `heatbus status`");
                }
                return Ok(());
            }
            Some(RolloutState::None) if started.elapsed() > ROLLOUT_NONE_GRACE => {
                println!("no device on its ports takes the release");
                return Ok(());
            }
            Some(RolloutState::Halted) => bail!("the rollout halted"),
            Some(RolloutState::Paused) => bail!("the rollout is paused"),
            _ if started.elapsed() > ROLLOUT_WAIT => {
                bail!("the rollout is not done after {} minutes", ROLLOUT_WAIT.as_secs() / 60)
            }
            _ => std::thread::sleep(Duration::from_secs(1)),
        }
    }
}

/// The setpoint `text` asks for: its word, and how it reads.
fn temperature_of(text: &str) -> Result<(u16, String)> {
    let setpoint = setting::find(&setting::ZONE, "setpoint")?;
    let value = setpoint.parse(text)?;
    Ok((value, setpoint.show(value)))
}

fn main() -> Result<()> {
    let args = Args::parse();
    let port = Port::serial(&args.device, args.baud).with_context(|| format!("opening {}", args.device))?;
    let mut net = Network::new(Master::new(port, args.unit, args.baud))?;
    match args.command {
        Command::Status => status(&mut net),
        Command::Zones { all } => zones(&mut net, all),
        Command::Zone { zone, changes } => {
            let page = net.find_zone(&zone)?;
            if !changes.is_empty() {
                change_zone(&mut net, page.number, page.actuators, changes)?;
                wait_down(&mut net)?;
            }
            show_zone(&mut net, page.number)
        }
        Command::Name { zone, name } => {
            let page = net.find_zone(&zone)?;
            net.name_zone(page.number, &name)?;
            wait_down(&mut net)?;
            println!("zone {} is now {}", page.number, if name.is_empty() { "unnamed" } else { &name });
            Ok(())
        }
        Command::Coordinator { coordinator, name } => coordinator_name(&mut net, coordinator, name.as_deref()),
        Command::Set { zone, temperature } => {
            let page = net.find_zone(&zone)?;
            let (value, shown) = temperature_of(&temperature)?;
            net.command(page.number, SetpointCommand::Set, Some(value), None)?;
            wait_down(&mut net)?;
            println!("{}: set to {}", page.label(), shown);
            Ok(())
        }
        Command::Hold { zone, temperature, length } => {
            let page = net.find_zone(&zone)?;
            let (value, shown) = temperature_of(&temperature)?;
            let seconds = setting::seconds(&length)?;
            ensure!(seconds >= 1, "a hold lasts 1s at least");
            net.command(page.number, SetpointCommand::Hold, Some(value), Some(seconds))?;
            wait_down(&mut net)?;
            println!("{}: held at {} for {length}", page.label(), shown);
            Ok(())
        }
        Command::Resume { zone } => {
            let page = net.find_zone(&zone)?;
            net.command(page.number, SetpointCommand::EndHold, None, None)?;
            wait_down(&mut net)?;
            println!("{}: hold ended", page.label());
            Ok(())
        }
        Command::Schedule { zone, file } => schedule(&mut net, &zone, file.as_deref()),
        Command::House { changes } => {
            if !changes.is_empty() {
                net.set_house(setting::parse_all(&setting::HOUSE, &changes)?)?;
                wait_down(&mut net)?;
            }
            print!("{}", show::house(&net.house()?));
            Ok(())
        }
        Command::Channels { coordinator, min_open, test, minutes } => {
            channels(&mut net, coordinator, min_open.as_deref(), test.map(|test| (test, minutes)))
        }
        Command::Ports { coordinator, set } => {
            let coordinator = coordinator.unwrap_or(Path::HERE);
            set_ports(&mut net, coordinator, &set)?;
            ports(&mut net, coordinator)
        }
        Command::Unit { room_unit, changes } => unit(&mut net, room_unit, &changes),
        Command::Restart { at } => restart(&mut net, at.unwrap_or(Path::HERE)),
        Command::Map { room_unit, zone } => map(&mut net, room_unit, &zone),
        Command::Network(args) => network(&mut net, &args),
        Command::Rollout { action } => {
            match action {
                Some(RolloutAction::Retry) => net.retry_rollout()?,
                Some(RolloutAction::Wait) => return wait_for_rollout(&mut net),
                Some(action) => net.pause_rollout(matches!(action, RolloutAction::Pause))?,
                None => {}
            }
            println!("{}", show::rollout(&net.own()?.rollout));
            Ok(())
        }
        Command::Clock { set } => {
            if set {
                set_clock(net.master())?;
                println!("set to the PC's clock");
            }
            let offsets = clock_offset(net.master(), 3)?;
            let mean = offsets.iter().sum::<i64>() / i64::try_from(offsets.len().max(1))?;
            println!("{} ms {} the PC's", mean.abs(), if mean < 0 { "behind" } else { "ahead of" });
            Ok(())
        }
        Command::Backup { file } => save(&mut net, &file),
        Command::Restore { file } => load(&mut net, &file),
    }
}

/// `heatbus network`'s arguments.
#[derive(clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "clap's flags, each a switch of its own")]
struct NetworkArgs {
    #[arg(value_name = "KEY=VALUE")]
    changes: Vec<String>,
    /// Ask for the Wi-Fi's password, without echo (or read stdin's
    /// first line where stdin is no terminal). It is never an argument,
    /// which a shell would keep in its history.
    #[arg(long, conflicts_with = "no_password")]
    password: bool,
    /// Clear the Wi-Fi's password, for an open network.
    #[arg(long)]
    no_password: bool,
    /// Ask for the MQTT broker's password, as --password does.
    #[arg(long, conflicts_with = "no_mqtt_password")]
    mqtt_password: bool,
    /// Clear the MQTT password.
    #[arg(long)]
    no_mqtt_password: bool,
    /// Give the admin page a new key and self-signed certificate, in place
    /// of one of your own uploaded there too;
    /// browsers that accepted the old one ask once more.
    #[arg(long)]
    renew_certificate: bool,
    /// Ask for the admin page's password, as --password does: 8 to 64
    /// bytes. A new one logs everyone out of the page.
    #[arg(long, conflicts_with = "no_admin_password")]
    admin_password: bool,
    /// Clear the admin page's password: nobody can log in.
    #[arg(long)]
    no_admin_password: bool,
    /// Log everyone out of the admin page, in every browser.
    #[arg(long)]
    log_out_everywhere: bool,
}

/// Change the root's network as `args` say, then show it.
fn network(net: &mut Network, args: &NetworkArgs) -> Result<()> {
    let passwords = Passwords {
        wifi: change(args.password, args.no_password),
        mqtt: change(args.mqtt_password, args.no_mqtt_password),
        admin: change(args.admin_password, args.no_admin_password),
    };
    set_network(net, &args.changes, passwords)?;
    if args.renew_certificate {
        net.renew_certificate()?;
    }
    if args.log_out_everywhere {
        net.log_out_everywhere()?;
    }
    print!("{}", show::network(&net.network()?));
    Ok(())
}

/// Which passwords to change: `Some(true)` asks for it, `Some(false)`
/// clears it.
#[derive(Clone, Copy)]
struct Passwords {
    wifi: Option<bool>,
    mqtt: Option<bool>,
    admin: Option<bool>,
}

/// A password's flags as [`Passwords`] takes them: ask for it, clear it,
/// or leave it.
const fn change(ask: bool, clear: bool) -> Option<bool> {
    if ask || clear { Some(ask) } else { None }
}

/// Change the root's network as `changes` say, and its passwords as
/// `passwords` say.
fn set_network(net: &mut Network, changes: &[String], passwords: Passwords) -> Result<()> {
    for c in changes {
        let Some((key, value)) = c.split_once('=') else { bail!("{c:?}: expected KEY=VALUE") };
        let value = value.trim();
        let reset = value == "default";
        match key.trim() {
            "root" => net.set_root(if reset { None } else { Some(on_off(value)?) })?,
            "wifi" => net.set_network_text(
                node_network::SSID,
                node_network::SSID_BYTES,
                if reset { "" } else { value },
                "the Wi-Fi's name",
            )?,
            "ntp" => net.set_network_text(
                node_network::NTP_SERVER,
                node_network::NTP_BYTES,
                if reset { "" } else { value },
                "the NTP server",
            )?,
            "mqtt" => net.set_network_text(
                node_network::MQTT_HOST,
                node_network::MQTT_BYTES,
                if reset || value == "off" { "" } else { value },
                "the MQTT broker",
            )?,
            "mqtt-port" => {
                let port = if reset { None } else { Some(value.parse::<u16>().context("mqtt-port: 1 to 65534")?) };
                ensure!(port.is_none_or(|p| (1..=65534).contains(&p)), "mqtt-port: 1 to 65534");
                net.set_mqtt_port(port)?;
            }
            "mqtt-tls" => net.set_mqtt_tls(if reset { None } else { Some(on_off(value)?) })?,
            "mqtt-tls-check" => net.set_mqtt_tls_check(if reset { None } else { Some(on_off(value)?) })?,
            "mqtt-commands" => net.set_mqtt_commands(if reset { None } else { Some(on_off(value)?) })?,
            "mqtt-ca" => {
                let der = if reset || value == "none" { Vec::new() } else { cert::load(value)? };
                net.set_mqtt_ca(&der)?;
            }
            "mqtt-user" => net.set_network_text(
                node_network::MQTT_USER,
                node_network::MQTT_BYTES,
                if reset { "" } else { value },
                "the MQTT user",
            )?,
            "mqtt-prefix" => net
                .set_network_text(
                    node_network::MQTT_PREFIX,
                    node_network::PREFIX_BYTES,
                    if reset { "" } else { value },
                    "the MQTT prefix",
                )
                .context("printable ASCII without spaces, + or #, and no / at either end")?,
            "admin-frame" => net
                .set_network_text(
                    node_network::ADMIN_FRAME,
                    node_network::FRAME_BYTES,
                    if reset || value == "none" { "" } else { value },
                    "who may frame the admin page",
                )
                .context("origins separated by spaces, printable ASCII without ; or ,")?,
            "password" | "mqtt-password" | "admin-password" => bail!(
                "a password is never an argument, which a shell would keep: use --password, --mqtt-password or \
                 --admin-password"
            ),
            other => bail!("{other:?}: the network's settings are {}", NETWORK_KEYS.join(", ")),
        }
    }
    if let Some(ask) = passwords.wifi {
        let text = if ask { ask_password("the Wi-Fi's password")? } else { String::new() };
        net.set_network_text(node_network::PASSWORD, node_network::PASSWORD_BYTES, &text, "the Wi-Fi's password")
            .context("a password is 8 to 63 printable ASCII characters, or 64 hex digits")?;
    }
    if let Some(ask) = passwords.mqtt {
        let text = if ask { ask_password("the MQTT password")? } else { String::new() };
        net.set_network_text(node_network::MQTT_PASSWORD, node_network::MQTT_BYTES, &text, "the MQTT password")?;
    }
    if let Some(ask) = passwords.admin {
        let text = if ask { ask_password("the admin page's password")? } else { String::new() };
        net.set_network_text(
            node_network::ADMIN_PASSWORD,
            heatbus_node::admin::password::MAX_BYTES,
            &text,
            "the admin page's password",
        )
        .context("a password is 8 to 64 bytes")?;
    }
    Ok(())
}

/// `on` or `off`.
fn on_off(text: &str) -> Result<bool> {
    match text {
        "on" | "yes" | "true" | "1" => Ok(true),
        "off" | "no" | "false" | "0" => Ok(false),
        _ => bail!("{text:?}: expected on or off"),
    }
}

/// A password, `what`, typed without echo at a terminal, else stdin's
/// first line. An empty one is an error, as clearing a password has a flag
/// of its own: Enter pressed too soon must not open the network.
fn ask_password(what: &str) -> Result<String> {
    use nix::sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr};
    use std::io::{BufRead, IsTerminal, Write};
    let stdin = std::io::stdin();
    let terminal = stdin.is_terminal();
    let mut line = String::new();
    if terminal {
        eprint!("{what}: ");
        std::io::stderr().flush().context("writing the prompt")?;
        let was = tcgetattr(&stdin).context("reading the terminal's settings")?;
        let mut quiet = was.clone();
        quiet.local_flags.remove(LocalFlags::ECHO);
        tcsetattr(&stdin, SetArg::TCSANOW, &quiet).context("turning echo off")?;
        let read = stdin.lock().read_line(&mut line);
        tcsetattr(&stdin, SetArg::TCSANOW, &was).context("turning echo back on")?;
        eprintln!();
        read.context("reading the password")?;
    } else {
        stdin.lock().read_line(&mut line).context("reading the password")?;
    }
    typed(what, &line)
}

/// The password `what` in `line`, as typed.
fn typed(what: &str, line: &str) -> Result<String> {
    let password = line.trim_end_matches(['\r', '\n']);
    ensure!(!password.is_empty(), "{what}: nothing was typed (--no-password or --no-mqtt-password clears it)");
    Ok(password.to_owned())
}

/// What the coordinator at `path` is called, the one at the port for none,
/// called `name` first where one is given.
fn coordinator_name(net: &mut Network, path: Option<Path>, name: Option<&str>) -> Result<()> {
    let path = path.unwrap_or(Path::HERE);
    if let Some(name) = name {
        net.set_board_name(path, name)?;
        wait_down(net)?;
    }
    let held = net.board_name(path)?.ok_or_else(|| {
        anyhow::anyhow!(
            "the coordinator at the port keeps no name for {path}: a firmware before names, or no port of it"
        )
    })?;
    let which = if path.is_here() { "this coordinator".to_owned() } else { format!("the coordinator at {path}") };
    println!("{which}: {}", if held.is_empty() { "no name" } else { held.as_str() });
    Ok(())
}

fn status(net: &mut Network) -> Result<()> {
    let own = net.own()?;
    let local = match own.clock.0 {
        heatbus_registers::na::U32 => String::new(),
        utc => jiff::Timestamp::from_second(i64::from(utc) + UNIX_2000_S)?
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M:%S")
            .to_string(),
    };
    // None with a firmware before names.
    if let Some(name) = net.board_name(Path::HERE)?
        && !name.is_empty()
    {
        println!("{}", name.as_str());
    }
    println!("{}", show::own(&own, &local));
    let devices = net.devices()?;
    if devices.is_empty() {
        println!("nothing below it yet");
    }
    for d in devices {
        println!("  {:<8} {}", d.entry.path.to_string(), show::device_line(&d));
    }
    Ok(())
}

fn zones(net: &mut Network, all: bool) -> Result<()> {
    let pages = net.zones_in_use(all)?;
    let state = net.zone_state()?;
    if pages.is_empty() {
        println!("no zone in use yet: `heatbus map UNIT ZONE` puts a room unit in a zone");
    }
    for page in &pages {
        let entry = state.iter().find(|(k, _)| *k == usize::from(page.number)).map(|(_, e)| e);
        println!("{}", show::zone_line(page, entry));
    }
    Ok(())
}

/// Write the levels and the week of the zone `zone` names from `file`, where
/// given; then show them.
fn schedule(net: &mut Network, zone: &str, file: Option<&std::path::Path>) -> Result<()> {
    let page = net.find_zone(zone)?;
    if let Some(file) = file {
        let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        net.set_week(page.number, &week::parse(&text)?)?;
        wait_down(net)?;
    }
    let (others, week) = net.week(page.number)?;
    let text = week::format(&others, &week);
    // A comment where the text is read back.
    if let Some(name) = net.followed_week(page.number)? {
        println!("# it follows the shared week {:?}: another week written here is the zone's own", name.as_str());
    }
    print!("{}", if text.is_empty() { "(Normal alone, all week)\n" } else { &text });
    Ok(())
}

fn show_zone(net: &mut Network, k: u16) -> Result<()> {
    let page = net.zone(k)?;
    let state = net.zone_state()?;
    let entry = state.iter().find(|(z, _)| *z == usize::from(k)).map(|(_, e)| e);
    let (others, week) = net.week(k)?;
    let week = week::format(&others, &week);
    let follows = net.followed_week(k)?;
    print!("{}", show::zone(&page, entry, &week, follows.as_ref().map(heatbus_node::text::Text::as_str)));
    Ok(())
}

/// Put the room unit at `unit` in the zone `zone` names, or in none; below,
/// wait until the coordinator that has its port holds it.
fn map(net: &mut Network, unit: Path, zone: &str) -> Result<()> {
    let (coordinator, port) = split_unit(unit)?;
    // The coordinator that has the port must be there, and have it.
    let count = net.ports_of(coordinator)?.len();
    let which = if coordinator.is_here() { "the coordinator at the port".to_owned() } else { coordinator.to_string() };
    ensure!((1..=count).contains(&usize::from(port)), "{which} has ports 1 to {count}");
    let k = if zone == "none" {
        // The zone that has it, as its coordinator shows, or as this one
        // holds it.
        let shown = net.zone_of_unit(unit)?;
        let held = || net.zones_in_use(true).map(|pages| pages.iter().find(|z| z.unit == unit).map(|z| z.number));
        let Some(k) = shown.map_or_else(held, |k| Ok(Some(k)))? else {
            println!("the room unit at {unit} is in no zone");
            return Ok(());
        };
        net.set_unit(k, Path::HERE)?;
        None
    } else {
        let k = net.find_zone(zone)?.number;
        net.set_unit(k, unit)?;
        Some(k)
    };
    if !coordinator.is_here() {
        wait_held(net, coordinator, |net| Ok(net.zone_of_unit(unit)? == k))?;
    }
    ports(net, coordinator)
}

/// Change what the room unit at `path` adds to its readings as `changes`
/// say, wait until it does, then show it.
fn unit(net: &mut Network, path: Path, changes: &[String]) -> Result<()> {
    let changes = setting::parse_all(&setting::UNIT, changes)?;
    let mut wanted = net.offsets_of(path)?;
    for &(i, word) in &changes {
        wanted[i] = word;
        net.set_board(path, setting::UNIT[i].reg, word)?;
    }
    if !changes.is_empty() {
        wait_held(net, path, |net| Ok(net.offsets_of(path)? == wanted))?;
    }
    println!("the room unit at {path}");
    // Every one of them: none is a default of the firmware's to mark.
    print!("{}", show::settings(&setting::UNIT, &wanted, u16::MAX));
    Ok(())
}

/// Restart the device at `path`, and wait until it is seen to run anew.
fn restart(net: &mut Network, path: Path) -> Result<()> {
    let which = if path.is_here() { "the coordinator at the port".to_owned() } else { path.to_string() };
    let before = net.lives(path)?;
    net.restart(path)?;
    let started = Instant::now();
    eprint!("waiting for {which} to be back ");
    // Meanwhile it, or the coordinator at the port, may not answer.
    while !net.lives(path).is_ok_and(|now| before.ended_by(now)) {
        ensure!(
            started.elapsed() < WAIT,
            "{which} was asked to restart, but shows no new start after {} s: see `heatbus status`",
            WAIT.as_secs()
        );
        eprint!(".");
        std::thread::sleep(Duration::from_secs(1));
    }
    eprintln!(" after {} s", started.elapsed().as_secs());
    println!("{which} restarted");
    Ok(())
}

/// Wait until what was just changed has reached every device it concerns,
/// as the coordinator's `down_pending` shows: room units on its ports and
/// coordinators below, each passing it on. Devices that cannot be reached
/// are not waited for, but named.
fn wait_down(net: &mut Network) -> Result<()> {
    let started = Instant::now();
    let mut shown = false;
    loop {
        let bits = net.down_pending()?;
        if bits == 0 {
            break;
        }
        if shown {
            eprint!(".");
        } else {
            eprint!("passing it down ({}) ", show::down(bits));
            shown = true;
        }
        ensure!(
            started.elapsed() < WAIT,
            "still on its way down after {} s ({}): `heatbus status` shows what answers",
            WAIT.as_secs(),
            show::down(bits)
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    if shown {
        let took = started.elapsed().as_secs();
        eprintln!(" after {took} s: {}", show::reached(&net.devices()?));
    }
    Ok(())
}

/// How long the tool waits for a change to reach the coordinators below,
/// which it does one hop a sweep at worst (`child::SWEEP_MS`).
const WAIT: Duration = Duration::from_secs(90);

/// Wait until the device at `path` below holds what was just set, as `held`
/// reads it back.
fn wait_held(net: &mut Network, path: Path, held: impl Fn(&mut Network) -> Result<bool>) -> Result<()> {
    let started = Instant::now();
    eprint!("waiting for {path} to hold it ");
    while !held(net)? {
        ensure!(started.elapsed() < WAIT, "not held after {} s: `heatbus status` shows what answers", WAIT.as_secs());
        eprint!(".");
        std::thread::sleep(Duration::from_secs(2));
    }
    eprintln!(" held after {} s", started.elapsed().as_secs());
    Ok(())
}

/// What `--test` asks.
#[derive(Clone, Debug)]
enum Test {
    /// The channel of this number, or the zone of this name, opened or else
    /// closed.
    Start(String, bool),
    /// None any more.
    End,
}

/// What to test and whether it is to be open, from `3=open`; none from `end`.
fn valve_test(text: &str) -> Result<Test> {
    if text.trim() == "end" {
        return Ok(Test::End);
    }
    let way = text.rsplit_once('=').context("a channel or a zone and `open` or `closed`, as 3=open, or `end`")?;
    let open = match way.1.trim() {
        "open" => true,
        "closed" => false,
        _ => bail!("valves are tested `open` or `closed`"),
    };
    Ok(Test::Start(way.0.trim().to_owned(), open))
}

/// Start or end a test of valves by hand for `minutes`, as `test` asks, on the
/// coordinator at `coordinator`, or on the one with the loops of the zone it
/// names, and wait until it holds it. Returns that coordinator.
fn test_valves(net: &mut Network, coordinator: Option<Path>, test: &Test, minutes: u32) -> Result<Path> {
    let here = coordinator.unwrap_or(Path::HERE);
    let (board, test) = match test {
        Test::End => (here, None),
        Test::Start(what, open) => {
            let (board, tested) = if let Ok(channel) = what.parse() {
                (here, Tested::Channel(channel))
            } else {
                let zone = net.find_zone(what)?;
                let board = zone.actuators.board;
                ensure!(zone.actuators.channels != 0, "no loop is set to zone {}", zone.number);
                ensure!(coordinator.is_none_or(|c| c == board), "zone {}'s loops are on {board}", zone.number);
                (board, Tested::Zone(zone.number.into()))
            };
            let now = net.utc_s()?.context("the coordinator's clock is not set: a test runs until a time")?;
            let test = ValveTest::new(tested, *open, u64::from(now) + u64::from(minutes) * 60);
            (board, Some(test.context("a channel is 0 to 31")?))
        }
    };
    net.set_valve_test(board, test)?;
    if !board.is_here() {
        wait_held(net, board, |net| Ok(net.valve_test(board)? == test))?;
    }
    Ok(board)
}

/// What is held by hand on a coordinator, and until when by the clock `utc_s`
/// of the one at the port.
fn tested_line(test: ValveTest, utc_s: Option<u32>) -> String {
    let what = match test.tested() {
        Tested::Channel(ch) => format!("channel {ch}"),
        Tested::Zone(k) => format!("every loop of zone {k}"),
    };
    let way = if test.is_open() { "open" } else { "closed" };
    let now_ms = utc_s.map(|now| u64::from(now) * 1000);
    let Some((now, ends)) = now_ms.and_then(|now| Some((now, test.ends_ms(now)?))) else {
        return format!("{what} held {way} by hand");
    };
    let at = i64::try_from(ends / 1000).ok().and_then(|s| jiff::Timestamp::from_second(s + UNIX_2000_S).ok());
    let at = at.map_or_else(String::new, |at| {
        format!(" until {}", at.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%H:%M:%S"))
    });
    format!("{what} held {way} by hand{at}, {} more", show::age(ends.saturating_sub(now) / 1000))
}

/// A port and its mode, from `2=room_unit`.
fn port_mode(text: &str) -> Result<(u16, PortMode)> {
    let (port, mode) = text.split_once('=').context("a port and its mode, such as 2=room_unit")?;
    let port = port.trim().parse().ok().filter(|port| (1..=PORTS).contains(&usize::from(*port)));
    let known = || PortMode::DEF.values.iter().map(|v| v.name).collect::<Vec<_>>().join(", ");
    let value = PortMode::DEF.values.iter().find(|v| v.name == mode.trim());
    let mode =
        value.and_then(|v| PortMode::from_raw(v.value)).with_context(|| format!("a mode is one of {}", known()))?;
    Ok((port.with_context(|| format!("a port is 1 to {PORTS}"))?, mode))
}

/// Set the modes `set` of ports of the coordinator at `coordinator`, and wait
/// until it holds them.
fn set_ports(net: &mut Network, coordinator: Path, set: &[(u16, PortMode)]) -> Result<()> {
    for &(port, mode) in set {
        net.set_board(coordinator, Ports::SETTINGS[usize::from(port) - 1], mode.raw())?;
    }
    if set.is_empty() || coordinator.is_here() {
        return Ok(());
    }
    wait_down(net)?;
    // A port not set whose device answers is found again at once (§4.9): it
    // never shows as not set.
    let stays: Vec<_> = set.iter().filter(|(_, mode)| *mode != PortMode::Unconfigured).collect();
    if stays.is_empty() {
        println!("a port not set takes the mode of a device that answers on it, by itself");
        return Ok(());
    }
    wait_held(net, coordinator, |net| {
        let ports = net.ports_of(coordinator)?;
        Ok(stays.iter().all(|&&(n, mode)| ports.iter().any(|p| p.number == n && p.mode == Some(mode))))
    })
}

fn ports(net: &mut Network, coordinator: Path) -> Result<()> {
    let ports = net.ports_of(coordinator)?;
    let devices = net.devices()?;
    let uplink = if coordinator.is_here() { net.own()?.header[6] } else { 0 };
    if !coordinator.is_here() {
        println!("coordinator {coordinator}, as last read:");
    }
    for port in &ports {
        if port.number == uplink {
            println!("port {:<2} the line to this PC", port.number);
            continue;
        }
        let name = port.zone.map(|k| net.zone(k).map(|z| z.name)).transpose()?;
        let path = u8::try_from(port.number).ok().and_then(|p| {
            let hops: Vec<u8> = coordinator.hops().chain([p]).collect();
            Path::from_hops(&hops).ok()
        });
        let device = devices.iter().find(|d| Some(d.entry.path) == path);
        println!("{}", show::port(port, name.as_deref(), device));
    }
    Ok(())
}

/// The keys of a zone's actuators, beside its page's settings.
const ACTUATOR_KEYS: [&str; 6] = ["board", "channels", "nc", "no", "lengths", "actuators"];

/// What each of [`ACTUATOR_KEYS`] takes and does, for `--help`.
const ACTUATOR_HELP: [(&str, &str, &str); 6] = [
    ("board", "here, or a path: 1, 2,1", "the coordinator whose channels drive the zone, from this one"),
    ("channels", "channel numbers: 0,2", "the channels that drive the zone (`heatbus channels` shows them)"),
    ("nc", "channel numbers: 2", "those of them that are normally closed, whatever the house's are"),
    ("no", "channel numbers: 2", "those that are normally open; in neither, one is as the house"),
    ("lengths", "0:42.5,2:20, or none", "how long the loop on each of them is, m; 0 forgets one, none all"),
    ("actuators", "none, default", "none: no actuators; default: forget them, and learn them from below"),
];

/// The network's keys, for `--help`; [`set_network`] takes them.
const NETWORK_HELP: [(&str, &str, &str); 12] = [
    (
        "root",
        "on, off",
        "whether this coordinator is the root: the top of the tree, and the only one that goes on the network; \
         default off",
    ),
    (
        "wifi",
        "a network's name (SSID), up to 32 bytes",
        "your existing Wi-Fi, which the root joins as a client: 2.4 GHz (the chip has no 5 GHz), open, WPA2 or \
         WPA3; default none",
    ),
    (
        "ntp",
        "a host name or address",
        "the time server; default the one your DHCP server advertises (option 42), else pool.ntp.org",
    ),
    (
        "mqtt",
        "a host name or address, or off",
        "the MQTT broker the root publishes to, for Home Assistant; default off",
    ),
    ("mqtt-tls", "on, off", "TLS 1.3 to the broker, encrypted; default off"),
    (
        "mqtt-tls-check",
        "on, off",
        "over TLS, take only a broker whose certificate is for its name and leads to Let's Encrypt's ECDSA root or \
         mqtt-ca; off takes any broker, encrypted but unchecked; default on",
    ),
    (
        "mqtt-commands",
        "on, off",
        "whether the root takes commands from the broker; off only publishes, and leaves Home Assistant no control; \
         default on",
    ),
    (
        "mqtt-ca",
        "a PEM or DER file, or none",
        "your own CA's root certificate (ECDSA, up to 1 KiB), trusted beside Let's Encrypt's; default none",
    ),
    ("mqtt-port", "1 to 65534", "the broker's port; default 1883, or 8883 over TLS"),
    ("mqtt-user", "a name, up to 64 bytes", "the broker's user (--mqtt-password asks for its password); default none"),
    (
        "mqtt-prefix",
        "up to 32 bytes: printable ASCII, no + or #, no / at either end",
        "what every topic starts with; default heatbus",
    ),
    (
        "admin-frame",
        "origins separated by spaces, up to 128 bytes, or none",
        "the sites that may show the admin page in a frame, such as Home Assistant's          (https://ha.example.com); default none: only the page itself",
    ),
];

/// The network's keys, for an error.
const NETWORK_KEYS: [&str; NETWORK_HELP.len()] = {
    let mut keys = [""; NETWORK_HELP.len()];
    let mut i = 0;
    while i < keys.len() {
        keys[i] = NETWORK_HELP[i].0;
        i += 1;
    }
    keys
};

/// The heading of each command's list of settings.
const SETTINGS: &str = "Settings, as KEY=VALUE (VALUE `default` resets one to the firmware's default)";

/// Rows of a fixed table, for [`setting::help`].
fn rows(table: &[(&str, &str, &str)]) -> Vec<setting::HelpRow> {
    table.iter().map(|&(k, v, a)| (k.to_owned(), a.to_owned(), vec![v.to_owned()])).collect()
}

/// `heatbus zone --help`'s list.
fn zone_help() -> String {
    format!(
        "{}\n{}\nExamples:\n  heatbus zone salon setpoint=21.5\n  \
         heatbus zone 3 min=16 max=24 hold=2h\n  heatbus zone salon board=1 channels=0,2 lengths=0:42.5,2:20\n  \
         heatbus zone hallway control=duty-cycle share=30",
        setting::help(
            SETTINGS,
            &setting::help_rows(&setting::ZONE, &[&Zone::DEFAULT.words()[..], &Zone::DEFAULT.drive_words()].concat())
        ),
        setting::help("Its actuators", &rows(&ACTUATOR_HELP)),
    )
}

/// `heatbus unit --help`'s list.
fn unit_help() -> String {
    format!(
        "{}\nExamples:\n  heatbus unit 2,1\n  heatbus unit 2,1 temperature=-0.35 humidity=1.5",
        setting::help(SETTINGS, &setting::help_rows(&setting::UNIT, &[0; setting::UNIT.len()]))
    )
}

/// `heatbus house --help`'s list.
fn house_help() -> String {
    format!(
        "{}\nExamples:\n  heatbus house language=english accent=blue\n  heatbus house utc-offset=+00:00 summer-adds=60",
        setting::help(SETTINGS, &setting::help_rows(&setting::HOUSE, &House::DEFAULT.words()))
    )
}

/// `heatbus network --help`'s list.
fn network_help() -> String {
    format!(
        "{}\nThe coordinator does not create a network or an access point of its own (one for setting up a \
         root\nwithout a network is planned, not built yet). `heatbus network` shows whether it joined, and if \
         not, why.\n\nExamples:\n  heatbus network root=on wifi=MyHomeWifi --password   \
         join your Wi-Fi; asks for its password\n  heatbus network ntp=default                           \
         back to DHCP's NTP server, or pool.ntp.org\n  \
         heatbus network mqtt=broker.lan mqtt-user=heatbus --mqtt-password\n                                                        \
         publish to your MQTT broker; asks for its password\n  \
         heatbus network mqtt-tls=on                           \
         over TLS, on port 8883 unless mqtt-port says\n  \
         heatbus network mqtt-ca=my-ca.pem                     \
         trust your own CA for the broker's certificate\n  \
         heatbus network admin-frame=https://ha.example.com    \
         let Home Assistant show the admin page in a frame\n  \
         heatbus network --renew-certificate                   \
         a new key and certificate for the admin page\n  \
         heatbus network --admin-password                      \
         the admin page's password; asks for it",
        setting::help(SETTINGS, &rows(&NETWORK_HELP))
    )
}

/// Examples under `heatbus --help`.
const EXAMPLES: &str = "Examples:
  heatbus -d /dev/ttyUSB0 status         the coordinator and everything below it
  heatbus zones                          the zones in use
  heatbus zone salon                     one zone in full
  heatbus zone --help                    a zone's settings, with their values
  heatbus hold salon 23 2h               23 °C for two hours
  heatbus restart 2,1                    restart the room unit on port 1 of the coordinator on port 2
  heatbus rollout                        where an update stands
  heatbus rollout wait                   follow it until the devices on its ports run the release";

/// Write what `changes` (KEY=VALUE each) say of zone `k`, whose actuators
/// are `held`: all of it read before any of it is written.
fn change_zone(net: &mut Network, k: u16, held: Actuators, changes: Vec<String>) -> Result<()> {
    let (actuators, settings): (Vec<String>, Vec<String>) =
        changes.into_iter().partition(|c| ACTUATOR_KEYS.iter().any(|k| c.starts_with(&format!("{k}="))));
    let settings = setting::parse_all(&setting::ZONE, &settings)?;
    let actuators = actuator_change(held, &actuators)?;
    if !settings.is_empty() {
        net.set_zone(k, settings)?;
    }
    match actuators {
        Change::Keep => Ok(()),
        Change::Set(actuators) => net.set_actuators(k, actuators),
        Change::Reset => net.reset_actuators(k),
    }
}

/// What the command line does to a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change<T> {
    /// Nothing.
    Keep,
    /// It is set to this.
    Set(T),
    /// It goes back to its default, unset.
    Reset,
}

/// What `changes` (KEY=VALUE of [`ACTUATOR_KEYS`]) do to a zone's
/// actuators, the rest of them as they are, `held`.
fn actuator_change(held: Actuators, changes: &[String]) -> Result<Change<Actuators>> {
    let (mut actuators, mut write, mut reset) = (held, false, false);
    let mut lengths = None;
    for change in changes {
        let (key, value) = change.split_once('=').expect("partitioned by its key");
        match key {
            "board" => {
                let board = if value == "here" { Path::HERE } else { value.parse()? };
                if board != actuators.board {
                    // Other channels, and other loops on them.
                    actuators = Actuators { board, lengths_dm: Actuators::NONE.lengths_dm, ..actuators };
                }
            }
            "channels" => actuators.channels = setting::channels(value)?,
            // Set to one type, a channel leaves the other.
            "nc" => {
                actuators.nc = setting::channels(value)?;
                actuators.no &= !actuators.nc;
            }
            "no" => {
                actuators.no = setting::channels(value)?;
                actuators.nc &= !actuators.no;
            }
            "lengths" => lengths = Some(setting::lengths(value)?),
            "actuators" if value == "none" => actuators = Actuators::NONE,
            "actuators" if value == "default" => reset = true,
            _ => bail!("actuators=none or actuators=default"),
        }
        write = true;
    }
    // Channels dropped take their type and their length with them.
    let mut actuators = actuators.only(actuators.channels);
    match lengths {
        Some(lengths) if lengths.is_empty() => actuators.lengths_dm = Actuators::NONE.lengths_dm,
        Some(lengths) => {
            for (ch, length) in lengths {
                ensure!(actuators.channels & 1 << ch != 0, "channel {ch} is none of the zone's");
                actuators.lengths_dm[ch] = length;
            }
        }
        None => {}
    }
    Ok(match (reset, write) {
        (true, _) => Change::Reset,
        (false, true) => Change::Set(actuators),
        (false, false) => Change::Keep,
    })
}

/// What each actuator channel of the coordinator at `coordinator` drives,
/// with valves tested by hand for some minutes, as `test` asks, and the
/// minimum open pipe length set to `min_open` first.
fn channels(
    net: &mut Network,
    coordinator: Option<Path>,
    min_open: Option<&str>,
    test: Option<(Test, u32)>,
) -> Result<()> {
    let tested = test.map(|(test, minutes)| test_valves(net, coordinator, &test, minutes)).transpose()?;
    let coordinator = tested.or(coordinator).unwrap_or(Path::HERE);
    if let Some(text) = min_open {
        let word = setting::MIN_OPEN.parse(text)?;
        if coordinator.is_here() {
            net.set_min_open_length(word)?;
        } else {
            net.set_board(coordinator, &co::MIN_OPEN_LENGTH, word)?;
            // Reset, it is the default, none.
            let wanted = if word == setting::NA_U16 { 0 } else { word };
            wait_held(net, coordinator, |net| Ok(net.min_open_length_of(coordinator)? == wanted))?;
        }
    }
    match net.valve_test(coordinator) {
        Ok(Some(test)) => println!("{}", tested_line(test, net.utc_s()?)),
        Ok(None) => {}
        Err(why) => println!("valves by hand: {why:#}"),
    }
    let shown = |min_open| if min_open == 0 { "none".to_owned() } else { setting::MIN_OPEN.show(min_open) };
    if coordinator.is_here() {
        println!("minimum open pipe length: {}", shown(net.min_open_length()?));
        let views = net.channels()?;
        if views.is_empty() {
            println!("this board has no actuator channels");
        }
        for view in views {
            let zone = view.zone.map(|k| net.zone(k)).transpose()?;
            let shown = |reg: &heatbus_registers::Reg, raw: Option<u16>| {
                raw.map_or_else(|| "?".to_owned(), |raw| reg.display(raw.into()).to_string())
            };
            let actuator = format!(
                "{:<16} {}, {}",
                shown(&co::CHANNEL_ACTUATOR, view.actuator.map(ActuatorType::raw)),
                shown(&co::CHANNEL_VALVE, view.valve.map(Valve::raw)),
                shown(&co::CHANNEL_FEED, view.feed.map(Feed::raw)),
            );
            println!("{}", show::channel(view.number, zone.as_ref(), &actuator));
        }
        return Ok(());
    }
    let house = net.house()?.words[setting::HOUSE.iter().position(|s| s.key == "actuators").expect("a house setting")];
    eprint!("reading the zones ");
    let pages = net.all_zones(|_| eprint!("."))?;
    eprintln!();
    let mut lines: Vec<(u32, String)> = Vec::new();
    for page in pages.iter().filter(|p| p.actuators.board == coordinator) {
        for ch in (0..32).filter(|c| page.actuators.channels & 1 << c != 0) {
            let actuator = page.actuators.type_of(usize::try_from(ch)?).map_or(house, ActuatorType::raw);
            let actuator = co::ACTUATOR_TYPE.display(actuator.into()).to_string();
            lines.push((ch, show::channel(u16::try_from(ch)?, Some(page), &actuator)));
        }
    }
    lines.sort();
    match net.min_open_length_of(coordinator) {
        Ok(min_open) => println!("minimum open pipe length: {}", shown(min_open)),
        Err(why) => println!("minimum open pipe length: {why:#}"),
    }
    println!("coordinator {coordinator}, as the zones here say:");
    if lines.is_empty() {
        println!("  no zone's actuators are there");
    }
    for (_, line) in &lines {
        println!("{line}");
    }
    Ok(())
}

/// Save the configuration to `file`.
fn save(net: &mut Network, file: &std::path::Path) -> Result<()> {
    eprint!("reading the zones ");
    let Taken { backup, untold } = backup::take(net, |_| eprint!("."))?;
    eprintln!();
    let text = format!(
        "# heatbus configuration, {}\n{}",
        jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M"),
        toml::to_string(&backup).context("writing the backup as TOML")?
    );
    std::fs::write(file, text).with_context(|| format!("writing {}", file.display()))?;
    for (path, why) in untold {
        eprintln!("not in it, of the device at {path}: {why:#}");
    }
    println!("{}: the house, {} ports, {} zones", file.display(), backup.ports.len(), backup.zones.len());
    if backup.network.as_ref().is_some_and(|n| !n.wifi.is_empty() || !n.mqtt.is_empty()) {
        println!("the passwords are not in it: a restore leaves the coordinator's as they are");
    }
    Ok(())
}

/// Restore the configuration from `file`.
fn load(net: &mut Network, file: &std::path::Path) -> Result<()> {
    let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let backup = Backup::parse(&text).with_context(|| format!("{} is not a backup", file.display()))?;
    eprint!("writing the zones ");
    let missed = backup::restore(net, &backup, |_| eprint!("."))?;
    eprintln!();
    wait_down(net)?;
    for (path, why) in missed {
        eprintln!("not restored for the device at {path}: {why:#}");
    }
    println!("restored from {}", file.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn a_ports_mode_is_read_by_its_name() {
        assert_eq!(port_mode("2=room_unit").unwrap(), (2, PortMode::RoomUnit));
        assert_eq!(port_mode("15 = unconfigured").unwrap(), (15, PortMode::Unconfigured));
        for bad in ["2", "0=room_unit", "16=room_unit", "x=room_unit", "2=roomunit"] {
            assert!(port_mode(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_zones_actuators_change_by_their_keys_and_a_wrong_one_changes_nothing() {
        let lengths = |of: [u16; 2]| core::array::from_fn(|ch| of.get(ch).copied().unwrap_or(0));
        let held = Actuators { channels: 0b11, nc: 0b10, lengths_dm: lengths([300, 70]), ..Actuators::NONE };
        let parse =
            |changes: &[&str]| actuator_change(held, &changes.iter().map(|&c| c.to_owned()).collect::<Vec<_>>());
        assert_eq!(parse(&[]).unwrap(), Change::Keep);
        let one = |of| Change::Set(Actuators { lengths_dm: lengths(of), ..held });
        assert_eq!(parse(&["lengths=0:42.5"]).unwrap(), one([425, 70]), "the other stays");
        assert_eq!(parse(&["lengths=1:0"]).unwrap(), one([300, 0]));
        assert_eq!(parse(&["lengths=none"]).unwrap(), one([0, 0]));
        let dropped = Actuators { channels: 0b01, nc: 0, lengths_dm: lengths([300, 0]), ..held };
        assert_eq!(parse(&["channels=0"]).unwrap(), Change::Set(dropped), "type and length go with a channel");
        let Change::Set(moved) = parse(&["board=1"]).unwrap() else { panic!("set") };
        assert_eq!((moved.channels, moved.length_dm()), (0b11, 0), "other loops there");
        assert_eq!(parse(&["no=0,1"]).unwrap(), Change::Set(Actuators { nc: 0, no: 0b11, ..held }));
        assert_eq!(parse(&["actuators=default"]).unwrap(), Change::Reset);
        assert!(parse(&["lengths=2:42.5"]).is_err(), "no channel of its");
        assert!(parse(&["lengths=0:42.5", "actuators=some"]).is_err());
    }

    #[test]
    fn an_empty_password_is_not_taken_for_clearing_it() {
        assert_eq!(typed("the password", "secret word \r\n").unwrap(), "secret word ");
        for nothing in ["", "\n", "\r\n"] {
            assert!(typed("the password", nothing).is_err(), "{nothing:?}");
        }
    }

    /// A command's argument named as one of the tool's own options is found
    /// only as the command runs, or by this.
    #[test]
    fn no_commands_argument_is_taken_for_the_tools_own() {
        Args::command().debug_assert();
        for path in ["1", "2,1"] {
            let args = Args::parse_from(["heatbus", "-d", "/dev/null", "restart", path]);
            assert!(matches!(args.command, Command::Restart { at: Some(at) } if at == path.parse().unwrap()));
        }
        assert!(matches!(Args::parse_from(["heatbus", "restart"]).command, Command::Restart { at: None }));
    }
}
