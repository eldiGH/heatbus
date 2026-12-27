//! `heatbus-modbus-cli`: a room unit's or a coordinator's registers by
//! name, and the coordinator's poll loop, from the host.

use std::fmt::Write as _;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use heatbus_modbus_cli::{
    ChildSession, Device, Master, Session, Target, baseline, clock_offset, firmware_image, fw_version, hold, inventory,
    read_all, read_name, read_week, refresh, release, set_clock, signature_path, update, version_text, wall, wanted,
    week, write, write_name, write_week, zones,
};
use heatbus_node::poll::changes::{Change, FullReadLog};
use heatbus_node::poll::child::{self, ChildPoller};
use heatbus_node::poll::commands;
use heatbus_node::poll::{Event, FULL_EVERY_MS, REMOVE_AFTER_MS, Request, STALE_AFTER};
use heatbus_node::update::sender::{Outcome, Step};
use heatbus_protocol::path::Path;
use heatbus_registers::bits::{inventory_status, zone_flags};
use heatbus_registers::enums::{SetpointSource, UpdateError};
use heatbus_registers::{Access, DEFAULT_UNIT_ID, Reg, coordinator as co, room_unit as ru};
use heatbus_serial::Port;

/// A Modbus RTU master for heatbus: read and write a room unit's or a
/// coordinator's registers by name, or poll a room unit as the coordinator
/// does.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Serial port: a USB ↔ RS-485 adapter, or the pty path that
    /// heatbus-node-sim prints.
    #[arg(long, short)]
    device: String,
    /// Baud rate.
    #[arg(long, default_value_t = 9600)]
    baud: u32,
    /// Modbus unit id.
    #[arg(long, default_value_t = DEFAULT_UNIT_ID)]
    unit: u8,
    /// Read the device at this path through the coordinator at the port,
    /// from its mirror (§4.3, §5.7): ports from that coordinator, as 1 or
    /// 3,1. Reads only.
    #[arg(long, global = true)]
    path: Option<Path>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Read registers by name or address; with none, every register of the
    /// device's block. Names are the device's own: its header says whether
    /// it is a room unit or a coordinator.
    Read { registers: Vec<String> },
    /// Write NAME=VALUE: one register with function 06, adjacent ones in one
    /// function 16 request. Values as `read` shows them, without the unit:
    /// 21.5, -0.25, heat, n/a, 0x8000.
    Write {
        #[arg(required = true)]
        assignments: Vec<String>,
    },
    /// List the devices the coordinator at the port holds (§4.6): path,
    /// whether stale, and seconds since each last answered.
    Inventory,
    /// Show zone ZONE's levels and its week on the coordinator at the port
    /// (§8.7), or write them from FILE: a line a level, "level 1 21.0",
    /// then a line per group of days, each a range and its level:
    /// "mon-fri 06:30-08:00 1  22:00-06:30 2". Half hours no range covers
    /// are Normal's, the zone's manual setpoint; an empty file leaves
    /// Normal alone, all week.
    Schedule { zone: u16, file: Option<std::path::PathBuf> },
    /// Show zone ZONE's name on the coordinator at the port, or set it to
    /// NAME (up to 24 bytes of UTF-8; "" clears it).
    Name { zone: u16, name: Option<String> },
    /// Show the zones the coordinator at the port regulates (§10.3, §10.4):
    /// open or closed, the target, the temperature, the duty and any
    /// failsafe level.
    Zones,
    /// Ask the coordinator at the port to read the device at PATH in full
    /// at once (`refresh_now`, §4.6), as 1 or 3,1.
    Refresh { target: Path },
    /// Send a firmware image to the device at the port, as its parent does
    /// (§12.7): into the partition it does not run from, while it goes on
    /// working; then have it boot the image on trial, and wait until it
    /// confirms the image or returns to the old one. A transfer of the same
    /// image cut short goes on where it stopped.
    Update {
        /// The image: a binary from the flash's start, as
        /// `rust-objcopy -O binary` makes from the firmware's ELF.
        image: std::path::PathBuf,
        /// The image's `fw_version`, major.minor: 0.2. Taken from its
        /// signature file, `<image>.sig`, where there is one; a root takes
        /// no image without it (`heatbus-release sign`).
        #[arg(long, value_name = "MAJOR.MINOR")]
        fw_version: Option<String>,
    },
    /// The clock of the coordinator at the port (§8.1): how far it is
    /// ahead of the PC's, measured at its second ticks to about ±12 ms;
    /// with `--set`, set to the PC's first.
    Clock {
        /// First set the coordinator's clock to the PC's, to the PC's second.
        #[arg(long)]
        set: bool,
        /// How many of its second ticks to measure.
        #[arg(long, default_value_t = 5)]
        ticks: usize,
    },
    /// Mirror the coordinator at the port as its parent coordinator does
    /// (§4.5): its inventory every second, and every 10 s its own block and
    /// each device below it through its selector and window. Prints events
    /// and failures, and after each sweep the subtree: path, kind, age as
    /// the parent sees it (absolute, §4.5), and a few registers.
    Mirror {
        /// Stop after this many seconds; without it, run until interrupted.
        #[arg(long)]
        seconds: Option<u64>,
        /// Print every request.
        #[arg(long, short)]
        verbose: bool,
    },
    /// Poll the room unit as the coordinator will: the header first,
    /// then the hot block every second and the full block when
    /// change counter moves, or every 30 s; then write what it keeps on the
    /// unit where the unit differs, and pass setpoint commands on once.
    /// Prints events, failures, writes, and what changed by each full read;
    /// uptime and countdowns only with -v.
    Poll {
        /// Keep NAME at VALUE on the unit, as a coordinator keeps its zone's
        /// policy, the glass's appearance and the condensation floor. A
        /// group named by any of its registers is kept whole: the rest of it
        /// takes the spec's defaults.
        #[arg(long = "set", value_name = "NAME=VALUE")]
        set: Vec<String>,
        /// Keep the unit's clock: this PC's local date and time, to the
        /// second, written when a full read shows the unit's clock unset or
        /// more than 2 s off (first sight, a reboot, summer time).
        #[arg(long)]
        clock: bool,
        /// Pass a new baseline on to the unit once, as HA does: 21.5. The
        /// unit clamps it to its limits, and a change at the wall later wins.
        #[arg(long, value_name = "TEMP")]
        setpoint: Option<String>,
        /// Pass a hold on to the unit once: TEMP:LENGTH, as 22.5:3d,
        /// 22.5:2h, 22.5:90m or 22.5:600 (seconds).
        #[arg(long, value_name = "TEMP:LENGTH", conflicts_with = "end_hold")]
        hold: Option<String>,
        /// End the unit's hold, once.
        #[arg(long)]
        end_hold: bool,
        /// Stop after this many seconds; without it, run until interrupted.
        #[arg(long)]
        seconds: Option<u64>,
        /// Print the link counters this often, in seconds.
        #[arg(long, default_value_t = 60)]
        stats: u64,
        /// Print every request, and every change each reply brings.
        #[arg(long, short)]
        verbose: bool,
    },
}

fn main() -> Result<()> {
    let args = Args::parse();
    let port = Port::serial(&args.device, args.baud)?;
    let mut master = Master::new(port, args.unit, args.baud);
    match args.command {
        Command::Read { registers } if registers.is_empty() => {
            let device = Device::find(&mut master, args.path)?;
            for (reg, bits) in read_all(&mut master, &device)? {
                print_reg(reg, bits);
            }
        }
        Command::Read { registers } => {
            let device = Device::find(&mut master, args.path)?;
            for name in registers {
                let target = Target::parse(device.block, &name)?;
                let words = device.read(&mut master, target.addr(), target.words())?;
                match target {
                    Target::Reg(reg) => print_reg(reg, reg.bits_from_words(&words).unwrap_or_default()),
                    Target::Addr(addr) => println!("{addr:#06x}  {:<24} {} ({:#06x})", "", words[0], words[0]),
                }
            }
        }
        Command::Write { assignments } => {
            let device = Device::find(&mut master, args.path)?;
            write(&mut master, &device, &assignments)?;
            println!("ok");
        }
        command @ (Command::Inventory
        | Command::Schedule { .. }
        | Command::Name { .. }
        | Command::Zones
        | Command::Refresh { .. }) => {
            anyhow::ensure!(args.path.is_none(), "this is the coordinator's at the port, not through --path");
            coordinator_command(&mut master, command)?;
        }
        Command::Update { image, fw_version: version } => {
            anyhow::ensure!(args.path.is_none(), "an update goes to the device at the port");
            update_command(&mut master, &image, version.as_deref())?;
        }
        Command::Clock { set, ticks } => {
            anyhow::ensure!(args.path.is_none(), "the clock is the coordinator's at the port");
            if set {
                set_clock(&mut master)?;
                println!("set to the PC's clock");
            }
            let offsets = clock_offset(&mut master, ticks)?;
            let mean = offsets.iter().sum::<i64>() / i64::try_from(offsets.len().max(1))?;
            let spread = offsets.iter().max().zip(offsets.iter().min()).map_or(0, |(max, min)| max - min);
            println!("ahead of the PC by {mean} ms (spread {spread} ms over {} ticks: {offsets:?})", offsets.len());
        }
        Command::Mirror { seconds, verbose } => {
            anyhow::ensure!(args.path.is_none(), "mirror mirrors the coordinator at the port, as its parent does");
            mirror(master, seconds, verbose)?;
        }
        Command::Poll { set, clock, setpoint, hold: held, end_hold, seconds, stats, verbose } => {
            anyhow::ensure!(args.path.is_none(), "poll polls the room unit at the port, as a coordinator does");
            let mut commands = Vec::new();
            commands.extend(setpoint.as_deref().map(baseline).transpose()?);
            commands.extend(held.as_deref().map(hold).transpose()?);
            commands.extend(end_hold.then_some(commands::Command::EndHold));
            poll(master, &args.device, &Keep { set, clock }, &commands, seconds, stats, verbose)?;
        }
    }
    Ok(())
}

/// Run a [`ChildSession`] and print what it mirrors.
fn mirror(master: Master, seconds: Option<u64>, verbose: bool) -> Result<()> {
    let mut session = ChildSession::new(master);
    let end_ms = seconds.map(|s| s * 1_000);
    // A sweep under way, printed once the poller waits again.
    let mut sweeping = false;
    while end_ms.is_none_or(|end| session.now_ms() < end) {
        let Some(step) = session.step(Duration::from_millis(200))? else { continue };
        let t = format!("{:>8.3}", Duration::from_millis(step.at_ms).as_secs_f64());
        match (step.problem, step.event) {
            (_, Some(event)) => println!("[{t}] {}: {event:?}", step.request),
            (Some(problem), None) => println!("[{t}] {}: {problem}", step.request),
            (None, None) if verbose => println!("[{t}] {}", step.request),
            (None, None) => {}
        }
        sweeping |= matches!(
            step.request,
            child::Request::Own | child::Request::Select(_) | child::Request::Status(_) | child::Request::Window(_)
        );
        if sweeping && session.poller.due_ms() > session.now_ms() {
            sweeping = false;
            print_subtree(&session.poller, session.now_ms());
        }
    }
    println!("{}", session.poller.counters());
    Ok(())
}

/// The child and the devices below it, as the parent sees them.
fn print_subtree(poller: &ChildPoller, now_ms: u64) {
    let age = |ms: Option<u64>| {
        ms.map_or_else(|| "n/a".to_owned(), |ms| format!("{:.1} s", Duration::from_millis(ms).as_secs_f64()))
    };
    if let Some(own) = poller.own() {
        let word = |reg: &Reg| own[usize::from(reg.addr)];
        println!(
            "  []        coordinator  {:>8}  fw {}  uptime {} s  errors {:#06x}",
            age(poller.age_ms(now_ms)),
            co::FW_VERSION.display(word(&co::FW_VERSION).into()),
            (u32::from(word(&co::UPTIME)) << 16) | u32::from(own[usize::from(co::UPTIME.addr) + 1]),
            word(&co::ERROR_FLAGS),
        );
    }
    for d in poller.devices() {
        let word = |reg: &Reg| d.word(reg.addr).unwrap_or(0);
        let (kind, detail) = if d.is_coordinator() {
            ("coordinator", format!("errors {:#06x}", word(&co::ERROR_FLAGS)))
        } else {
            ("room unit", format!("temp_air {}", ru::TEMP_AIR.display(word(&ru::TEMP_AIR).into())))
        };
        let stale = if d.is_stale() || poller.is_stale() { "stale" } else { "" };
        println!(
            "  {:<9} {kind:<12} {:>8}  fw {}  {detail} {stale}",
            d.path().to_string(),
            age(d.age_ms(now_ms)),
            ru::FW_VERSION.display(word(&ru::FW_VERSION).into()),
        );
    }
}

/// `bytes` in hex.
/// `modbus-cli update`: send `image`, with its signature file where there
/// is one, to the device at the port.
fn update_command(master: &mut Master, image: &std::path::Path, version: Option<&str>) -> Result<()> {
    let version = version.map(fw_version).transpose()?;
    let bytes = std::fs::read(image).with_context(|| format!("reading {}", image.display()))?;
    let sig_path = signature_path(image);
    let sig = match std::fs::read_to_string(&sig_path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {}", sig_path.display())),
    };
    let sent = firmware_image(&bytes)?;
    let release = release(&sent, sig.as_deref(), version)?;
    println!("{} bytes, SHA-256 {}, version {}", sent.len(), hex(&sent.sha256()), version_text(release.version));
    match (release.signature, release.untrusted) {
        (None, _) => println!("unsigned: a root refuses it (heatbus-release sign)"),
        (Some(_), None) => println!("signed with the release key"),
        (Some(_), Some(e)) => eprintln!("signed, but not with the key of this build ({e}): a root of it refuses it"),
    }
    if let Some(ms) = master.shorten_latency().filter(|&ms| ms > 1) {
        eprintln!(
            "the adapter's latency timer is {ms} ms: the transfer will take a third longer at 115200 baud, \
             and several times longer at 1 Mbaud (docs/notes/commands.md, \"The adapter's latency timer\")"
        );
    }
    let (outcome, error) = update(master, sent, release, |s| match s.step() {
        Step::Chunk => {
            if s.offset() % (16 * 240) == 0 {
                println!("  {:>7} / {} bytes at {} baud", s.offset(), s.size(), s.baud());
            }
        }
        Step::Identify | Step::Fast => {}
        step => println!("{step:?} (the device ran {}.{})", s.previous() >> 8, s.previous() & 0xFF),
    })?;
    println!("{outcome}");
    match error {
        Some(UpdateError::Signature) => {
            eprintln!("the device takes signed releases only: sign the image (heatbus-release sign)");
        }
        Some(UpdateError::None) | None => {}
        Some(error) => eprintln!("the device's update_error: {}", error.name()),
    }
    anyhow::ensure!(matches!(outcome, Outcome::Confirmed | Outcome::Current), "the update did not take");
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn print_reg(reg: &Reg, bits: u32) {
    if reg.access == Access::Write {
        println!("{:#06x}  {:<24} (write-only)", reg.addr, reg.name);
    } else {
        println!("{:#06x}  {:<24} {}", reg.addr, reg.name, reg.display(bits));
    }
}

/// What a poll keeps on the unit.
struct Keep {
    /// `NAME=VALUE` assignments.
    set: Vec<String>,
    /// The PC's local time as the unit's clock.
    clock: bool,
}

fn poll(
    master: Master,
    device: &str,
    keep: &Keep,
    commands: &[commands::Command],
    seconds: Option<u64>,
    stats: u64,
    verbose: bool,
) -> Result<()> {
    let unit = master.unit();
    let mut session = Session::new(master);
    session.poller.want(wanted(&keep.set)?)?;
    for &command in commands {
        session.poller.command(command).with_context(|| format!("{command}"))?;
    }
    let until_ms = seconds.map(|s| s * 1000);
    let stats_ms = stats.max(1) * 1000;
    let mut next_stats = stats_ms;
    let mut full_reads = FullReadLog::new();
    println!("polling unit {unit} on {device}");
    if !keep.set.is_empty() {
        println!("keeping {}", keep.set.join(", "));
    }
    if keep.clock {
        println!("keeping its clock: this PC's local time");
    }
    for command in commands {
        println!("passing on once: {command}");
    }
    loop {
        let now = session.now_ms();
        if until_ms.is_some_and(|u| now >= u) {
            break;
        }
        if keep.clock {
            session.poller.set_wall(now, wall(&jiff::ZonedDateTime::now()));
        }
        if now >= next_stats {
            println!("[{}] {}", stamp(now), session.poller.counters());
            let pending = session.poller.pending(now);
            if !pending.is_empty() {
                println!("[{}] pending: {pending}", stamp(now));
            }
            next_stats += stats_ms;
        }
        let Some(step) = session.step(Duration::from_millis(100))? else { continue };
        let (t, request) = (stamp(step.at_ms), step.request);
        match step.problem {
            Some(problem) => println!("[{t}] {request}: {problem}"),
            None if verbose || matches!(request, Request::Write(_) | Request::Command(_)) => {
                println!("[{t}] {request}");
            }
            None => {}
        }
        if let Some(event) = step.event {
            println!("[{t}] {}", describe_event(event));
        }
        // Without -v: what each full read brought, ticking registers left out.
        let full_read: Vec<Change> = full_reads.update(&session.poller, request).collect();
        let shown = if verbose { step.changes } else { full_read };
        for Change { reg, old, new } in shown {
            match old {
                None => println!("[{t}]   {:<24} {}", reg.name, reg.display(new)),
                Some(old) => println!("[{t}]   {:<24} {} → {}", reg.name, reg.display(old), reg.display(new)),
            }
        }
    }
    println!("[{}] {}", stamp(session.now_ms()), session.poller.counters());
    Ok(())
}

fn describe_event(event: Event) -> String {
    match event {
        Event::Online => "ONLINE".into(),
        Event::Stale => format!("STALE: {STALE_AFTER} polls in a row failed; the mirror is ageing"),
        Event::Removed => format!("REMOVED: stale for {} min; the mirror is dropped", REMOVE_AFTER_MS / 60_000),
        Event::Incompatible { protocol_version, device_type, fw_version } => format!(
            "INCOMPATIBLE: protocol_version {}, device_type {}, fw_version {}; \
             this coordinator polls room units with protocol_version {}.x",
            ru::PROTOCOL_VERSION.display(u32::from(protocol_version)),
            ru::DEVICE_TYPE.display(u32::from(device_type)),
            ru::FW_VERSION.display(u32::from(fw_version)),
            heatbus_registers::PROTOCOL_MAJOR
        ),
        Event::Refused { request, code } => format!(
            "REFUSED: {request}: {}; {}",
            heatbus_protocol::master::MasterError::Exception(code),
            match request {
                Request::Command(_) => "dropped",
                _ => "not tried again until what is kept changes",
            }
        ),
        Event::NotHeld(write) => format!(
            "NOT HELD: write {write} was accepted, but the unit shows another value; tried again in {} s",
            FULL_EVERY_MS / 1_000
        ),
        Event::Superseded(command) => {
            format!("SUPERSEDED: {command} waited, and the unit's setpoint changed meanwhile; dropped")
        }
        Event::ChildRefused { kept, code } => format!(
            "REFUSED: {kept}: {}; not tried again until what is kept changes",
            heatbus_protocol::master::MasterError::Exception(code)
        ),
        Event::ChildNotHeld(kept) => format!(
            "NOT HELD: {kept} accepted, but the child shows otherwise; tried again in {} s",
            heatbus_node::poll::child::KEEP_RETRY_MS / 1_000
        ),
    }
}

/// A command about the coordinator at the port itself: its inventory, a
/// zone's week or name, the zones it regulates, a refresh.
fn coordinator_command(master: &mut Master, command: Command) -> Result<()> {
    match command {
        Command::Inventory => {
            let (version, entries) = inventory(master)?;
            println!("inventory_version {version}, {} devices", entries.len());
            for e in entries {
                let stale = if e.status & inventory_status::STALE != 0 { "stale" } else { "" };
                let age = e.age_s.map_or_else(|| "n/a".to_owned(), |s| format!("{s} s"));
                println!("{:<12} {:<6} {age}", e.path.to_string(), stale);
            }
        }
        Command::Schedule { zone, file } => {
            if let Some(file) = file {
                let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
                let (others, week) = week::parse(&text)?;
                write_week(master, zone, &others, &week)?;
            }
            let (others, week) = read_week(master, zone)?;
            let text = week::format(&others, &week);
            print!("{}", if text.is_empty() { "empty: the zone follows its manual setpoint\n" } else { &text });
        }
        Command::Name { zone, name } => {
            if let Some(name) = name {
                write_name(master, zone, &name)?;
            }
            let name = read_name(master, zone)?;
            println!("zone {zone}: {}", if name.is_empty() { "no name" } else { &name });
        }
        Command::Zones => {
            print_zones(master)?;
        }
        Command::Refresh { target } => {
            refresh(master, target)?;
            println!("ok");
        }
        _ => anyhow::bail!("not a command about the coordinator itself"),
    }
    Ok(())
}

fn stamp(ms: u64) -> String {
    format!("{:>5}.{:03}", ms / 1000, ms % 1000)
}

/// Print the zones the coordinator at the port regulates.
fn print_zones(master: &mut Master) -> Result<()> {
    let (version, zones) = zones(master)?;
    println!("zone_state_version {version}, {} zones regulated", zones.len());
    for (k, z) in zones {
        let names = [
            (zone_flags::HOLDING, "holding"),
            (zone_flags::LOST, "lost"),
            (zone_flags::CONDENSATION, "condensation"),
            (zone_flags::CONDENSATION_CAPPED, "condensation-capped"),
            (zone_flags::BOOT, "boot"),
            (zone_flags::CLAMPED, "clamped"),
            (zone_flags::NO_CLOCK, "no-clock"),
        ];
        let open = if z.flags & zone_flags::OPEN != 0 { "open" } else { "closed" };
        let flags: Vec<_> =
            core::iter::once(open).chain(names.iter().filter(|(b, _)| z.flags & b != 0).map(|(_, n)| *n)).collect();
        let flags = flags.join(" ");
        let target = z.target.map_or_else(|| "n/a".to_owned(), |t| format!("{:.1} °C", f32::from(t) / 10.0));
        let temp = z.temperature.map_or_else(|| "n/a".to_owned(), |t| format!("{:.2} °C", f32::from(t) / 100.0));
        let source = match z.source {
            Some(SetpointSource::Manual) => "manual",
            Some(SetpointSource::Schedule) => "schedule",
            Some(SetpointSource::Hold) => "hold",
            Some(SetpointSource::NoClock) => "manual (no clock)",
            Some(SetpointSource::DutyCycle) => "duty cycle",
            None => "?",
        };
        let name = read_name(master, u16::try_from(k)?)?;
        println!(
            "zone {k:<3} {name:<24} {flags:<24} target {target:<9} room {temp:<9} duty {:>3} %  from {source}",
            z.duty_pct
        );
    }
    Ok(())
}
