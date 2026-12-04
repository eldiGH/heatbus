//! `heatbus-modbus-cli`: a room unit's registers by name, and the
//! coordinator's poll loop, from the host.

use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand};
use heatbus_modbus_cli::{
    Master, Session, Target, bits_in, describe_counters, describe_problem, read, shown_registers, write,
};
use heatbus_node::poll::{Change, Event, Read, TICKING, changes};
use heatbus_registers::{Access, DEFAULT_UNIT_ID, Reg, room_unit as ru};
use heatbus_serial::Port;

/// A Modbus RTU master for heatbus: read and write a room unit's registers
/// by name, or poll it as the coordinator will.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Serial port: a USB ↔ RS-485 adapter, or the pty path that
    /// heatbus-node-sim prints.
    #[arg(long, short)]
    device: String,
    #[arg(long, default_value_t = 9600)]
    baud: u32,
    /// Modbus unit id.
    #[arg(long, default_value_t = DEFAULT_UNIT_ID)]
    unit: u8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Read registers by name or address; with none, the whole room unit block
    /// in one request.
    Read { registers: Vec<String> },
    /// Write NAME=VALUE: one register with function 06, adjacent ones in one
    /// function 16 request. Values as `read` shows them, without the unit:
    /// 21.5, -0.25, heat, n/a, 0x8000.
    Write {
        #[arg(required = true)]
        assignments: Vec<String>,
    },
    /// Poll the room unit as the coordinator will: the header first,
    /// then the hot block every second and the full block when
    /// change_counter moves, or every 30 s. Prints events, failures, and
    /// what changed by each full read; uptime and countdowns only with -v.
    Poll {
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
            let block = read(&mut master, ru::BASE, ru::LEN)?;
            for reg in shown_registers() {
                if let Some(bits) = bits_in(&block, reg) {
                    print_reg(reg, bits);
                }
            }
        }
        Command::Read { registers } => {
            for name in registers {
                let target = Target::parse(&name)?;
                let words = read(&mut master, target.addr(), target.words())?;
                match target {
                    Target::Reg(reg) => print_reg(reg, reg.bits_from_words(&words).unwrap_or_default()),
                    Target::Addr(addr) => println!("{addr:#06x}  {:<24} {} ({:#06x})", "", words[0], words[0]),
                }
            }
        }
        Command::Write { assignments } => {
            write(&mut master, &assignments)?;
            println!("ok");
        }
        Command::Poll { seconds, stats, verbose } => poll(master, &args.device, seconds, stats, verbose)?,
    }
    Ok(())
}

fn print_reg(reg: &Reg, bits: u32) {
    if reg.access == Access::Write {
        println!("{:#06x}  {:<24} (write-only)", reg.addr, reg.name);
    } else {
        println!("{:#06x}  {:<24} {}", reg.addr, reg.name, reg.display(bits));
    }
}

fn poll(master: Master, device: &str, seconds: Option<u64>, stats: u64, verbose: bool) -> Result<()> {
    let unit = master.unit();
    let mut session = Session::new(master);
    let until_ms = seconds.map(|s| s * 1000);
    let stats_ms = stats.max(1) * 1000;
    let mut next_stats = stats_ms;
    // The mirror as of the last full read, to show what each full read brought.
    let mut last_full: Option<[u16; ru::LEN as usize]> = None;
    println!("polling unit {unit} on {device}");
    loop {
        let now = session.now_ms();
        if until_ms.is_some_and(|u| now >= u) {
            break;
        }
        if now >= next_stats {
            println!("[{}] {}", stamp(now), describe_counters(session.poller.counters()));
            next_stats += stats_ms;
        }
        let Some(step) = session.step(Duration::from_millis(100))? else { continue };
        let t = stamp(step.at_ms);
        let read = match step.read {
            Read::Header => "header",
            Read::Hot => "hot block",
            Read::Full => "full block",
        };
        match step.problem {
            Some(problem) => println!("[{t}] {read}: {}", describe_problem(problem)),
            None if verbose => println!("[{t}] {read}"),
            None => {}
        }
        if let Some(event) = step.event {
            println!("[{t}] {}", describe_event(event));
            if matches!(event, Event::Removed | Event::Incompatible { .. }) {
                last_full = None;
            }
        }
        let shown = if verbose {
            step.changes
        } else if step.read == Read::Full
            && step.problem.is_none()
            && let Some(mirror) = session.poller.mirror()
        {
            let first = last_full.is_none();
            let changed: Vec<Change> = changes(last_full.as_ref(), mirror)
                .filter(|c| first || !TICKING.iter().any(|r| r.addr == c.reg.addr))
                .collect();
            last_full = Some(*mirror);
            changed
        } else {
            Vec::new()
        };
        for Change { reg, old, new } in shown {
            match old {
                None => println!("[{t}]   {:<24} {}", reg.name, reg.display(new)),
                Some(old) => println!("[{t}]   {:<24} {} → {}", reg.name, reg.display(old), reg.display(new)),
            }
        }
    }
    println!("[{}] {}", stamp(session.now_ms()), describe_counters(session.poller.counters()));
    Ok(())
}

fn describe_event(event: Event) -> String {
    match event {
        Event::Online => "ONLINE".into(),
        Event::Stale => "STALE: three polls in a row failed; the mirror is ageing".into(),
        Event::Removed => "REMOVED: stale for 30 min; the mirror is dropped".into(),
        Event::Incompatible { protocol_version, device_type, fw_version } => format!(
            "INCOMPATIBLE: protocol_version {}, device_type {}, fw_version {}; \
             this coordinator polls room units with protocol_version {}.x",
            ru::PROTOCOL_VERSION.display(protocol_version as u32),
            ru::DEVICE_TYPE.display(device_type as u32),
            ru::FW_VERSION.display(fw_version as u32),
            heatbus_registers::PROTOCOL_MAJOR
        ),
    }
}

fn stamp(ms: u64) -> String {
    format!("{:>9.3}", ms as f64 / 1000.0)
}
