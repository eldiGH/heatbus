//! `heatbus`: the heatbus network in human terms, from a PC on the bus.

use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use heatbus::backup::{self, Backup};
use heatbus::net::Network;
use heatbus::setting::{self, Setting};
use heatbus::show;
use heatbus_modbus_cli::{Master, clock_offset, set_clock, week};
use heatbus_registers::DEFAULT_UNIT_ID;
use heatbus_registers::enums::SetpointCommand;
use heatbus_serial::Port;

/// The heatbus network in human terms: zones by name, the house's
/// settings, ports, weeks, updates and backups, through the coordinator a
/// USB ↔ RS-485 adapter is plugged into (usually the root's free port).
#[derive(Parser)]
#[command(version)]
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
    /// KEY=VALUE: mode=manual setpoint=21.5 min=16 max=24 hold=2h
    /// forever=on guard=on margin=5; VALUE `default` resets one.
    Zone {
        zone: String,
        #[arg(value_name = "KEY=VALUE")]
        changes: Vec<String>,
    },
    /// Name a zone (up to 24 bytes; "" clears the name).
    Name { zone: String, name: String },
    /// Set a zone's temperature for good, as HA does: in a manual zone its
    /// setpoint, in an auto one until the week's next change.
    Set { zone: String, temperature: String },
    /// Hold a zone at a temperature for a while: `hold salon 23 2h`.
    Hold { zone: String, temperature: String, length: String },
    /// End a zone's hold.
    Resume { zone: String },
    /// Show a zone's week, or write it from FILE: a line per group of days,
    /// "mon-fri 06:30-08:00 21.0  22:00-06:30 18.0"; the rest of the week
    /// is the manual setpoint.
    Schedule { zone: String, file: Option<PathBuf> },
    /// Show the house's settings, or change them as KEY=VALUE:
    /// language=english accent=blue utc-offset=+01:00; `default` resets.
    House {
        #[arg(value_name = "KEY=VALUE")]
        changes: Vec<String>,
    },
    /// The coordinator's ports: what each does, its zone, what is on it.
    Ports,
    /// Say which zone the room unit on PORT is in (a number or a name), or
    /// `none`.
    Map { port: u16, zone: String },
    /// Updates of the devices below: show, `pause` or `resume`.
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
    /// what is set but missing from it is reset.
    Restore { file: PathBuf },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum RolloutAction {
    Pause,
    Resume,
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
                net.set_zone(page.number, parse(&setting::ZONE, &changes)?)?;
            }
            show_zone(&mut net, page.number)
        }
        Command::Name { zone, name } => {
            let page = net.find_zone(&zone)?;
            net.name_zone(page.number, &name)?;
            println!("zone {} is now {}", page.number, if name.is_empty() { "unnamed" } else { &name });
            Ok(())
        }
        Command::Set { zone, temperature } => {
            let page = net.find_zone(&zone)?;
            let value = setting::find(&setting::ZONE, "setpoint")?.parse(&temperature)?;
            net.command(page.number, SetpointCommand::Set, Some(value), None)?;
            println!("{}: set to {}", page.label(), setting::ZONE[7].show(value));
            Ok(())
        }
        Command::Hold { zone, temperature, length } => {
            let page = net.find_zone(&zone)?;
            let value = setting::find(&setting::ZONE, "setpoint")?.parse(&temperature)?;
            let seconds = setting::seconds(&length)?;
            ensure!((1..=65_535).contains(&seconds), "a hold lasts from 1s to 18h12m");
            net.command(page.number, SetpointCommand::Hold, Some(value), Some(u16::try_from(seconds)?))?;
            println!("{}: held at {} for {length}", page.label(), setting::ZONE[7].show(value));
            Ok(())
        }
        Command::Resume { zone } => {
            let page = net.find_zone(&zone)?;
            net.command(page.number, SetpointCommand::EndHold, None, None)?;
            println!("{}: hold ended", page.label());
            Ok(())
        }
        Command::Schedule { zone, file } => {
            let page = net.find_zone(&zone)?;
            if let Some(file) = file {
                let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
                net.set_grid(page.number, &week::parse(&text)?)?;
            }
            let text = week::format(&net.grid(page.number)?);
            print!("{}", if text.is_empty() { "(empty: the manual setpoint all week)\n" } else { &text });
            Ok(())
        }
        Command::House { changes } => {
            if !changes.is_empty() {
                net.set_house(parse(&setting::HOUSE, &changes)?)?;
            }
            print!("{}", show::house(&net.house()?));
            Ok(())
        }
        Command::Ports => ports(&mut net),
        Command::Map { port, zone } => {
            let k = if zone == "none" { None } else { Some(net.find_zone(&zone)?.number) };
            net.map_port(port, k)?;
            ports(&mut net)
        }
        Command::Rollout { action } => {
            if let Some(action) = action {
                net.pause_rollout(matches!(action, RolloutAction::Pause))?;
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

/// `KEY=VALUE` assignments to `settings`: `(index, word)`.
fn parse(settings: &'static [Setting], changes: &[String]) -> Result<Vec<(usize, u16)>> {
    changes
        .iter()
        .map(|c| {
            let Some((key, value)) = c.split_once('=') else { bail!("{c:?}: expected KEY=VALUE") };
            let s = setting::find(settings, key.trim())?;
            let i = settings.iter().position(|x| x == s).expect("found among them");
            Ok((i, s.parse(value)?))
        })
        .collect()
}

fn status(net: &mut Network) -> Result<()> {
    let own = net.own()?;
    let local = match own.clock.0 {
        heatbus_registers::na::U32 => String::new(),
        utc => jiff::Timestamp::from_second(i64::from(utc) + 946_684_800)?
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M:%S")
            .to_string(),
    };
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
    let ports = net.ports()?;
    if pages.is_empty() {
        println!("no zone in use yet: `heatbus map PORT ZONE` puts a room unit's zone in use");
    }
    for page in &pages {
        let entry = state.iter().find(|(k, _)| *k == usize::from(page.number)).map(|(_, e)| e);
        let port = ports.iter().find(|p| p.zone == Some(page.number)).map(|p| p.number);
        println!("{}", show::zone_line(page, entry, port));
    }
    Ok(())
}

fn show_zone(net: &mut Network, k: u16) -> Result<()> {
    let page = net.zone(k)?;
    let state = net.zone_state()?;
    let entry = state.iter().find(|(z, _)| *z == usize::from(k)).map(|(_, e)| e);
    let port = net.ports()?.iter().find(|p| p.zone == Some(k)).map(|p| p.number);
    let week = week::format(&net.grid(k)?);
    print!("{}", show::zone(&page, entry, port, &week));
    Ok(())
}

fn ports(net: &mut Network) -> Result<()> {
    let ports = net.ports()?;
    let devices = net.devices()?;
    let uplink = net.own()?.header[6];
    for port in &ports {
        if port.number == uplink {
            println!("port {:<2} the line to this PC", port.number);
            continue;
        }
        let name = port.zone.map(|k| net.zone(k).map(|z| z.name)).transpose()?;
        let device = devices.iter().find(|d| {
            d.entry.path.first() == Some(u8::try_from(port.number).unwrap_or(0)) && d.entry.path.rest().is_here()
        });
        println!("{}", show::port(port, name.as_deref(), device));
    }
    Ok(())
}

/// Save the configuration to `file`.
fn save(net: &mut Network, file: &std::path::Path) -> Result<()> {
    eprint!("reading the zones ");
    let backup = backup::take(net, |_| eprint!("."))?;
    eprintln!();
    let text = format!(
        "# heatbus configuration, {}\n{}",
        jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M"),
        toml::to_string(&backup).context("writing the backup as TOML")?
    );
    std::fs::write(file, text).with_context(|| format!("writing {}", file.display()))?;
    println!("{}: the house, {} ports, {} zones", file.display(), backup.ports.len(), backup.zones.len());
    Ok(())
}

/// Restore the configuration from `file`.
fn load(net: &mut Network, file: &std::path::Path) -> Result<()> {
    let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let backup: Backup = toml::from_str(&text).with_context(|| format!("{} is not a backup", file.display()))?;
    eprint!("writing the zones ");
    backup::restore(net, &backup, |_| eprint!("."))?;
    eprintln!();
    println!("restored from {}", file.display());
    Ok(())
}
