//! `heatbus-node-sim`: a simulated room unit on a pty or a serial port, or
//! with `--root`, a simulated house serving the admin page's routes.

use std::io::BufRead;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;
use heatbus_node_sim::admin::{self, Root};
use heatbus_node_sim::house::House;
use heatbus_node_sim::sim::Sim;
use heatbus_serial::Port;

/// A simulated heatbus room unit. Without --device it creates a
/// pseudo-terminal and prints its path; point any Modbus RTU master at it.
/// Type `help` for console commands. With --root, a simulated house
/// instead: a root with four room units and a child coordinator with five,
/// serving the admin page's routes and its live feed over plain HTTP.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Serve on this serial port (e.g. a USB ↔ RS-485 adapter) instead of a pty.
    #[arg(long)]
    device: Option<String>,
    /// Baud rate for --device.
    #[arg(long, default_value_t = 9600)]
    baud: u32,
    /// Also make the pty reachable at this path (a symlink, replaced if it exists).
    #[arg(long)]
    link: Option<PathBuf>,
    /// Modbus unit id to answer to.
    #[arg(long, default_value_t = heatbus_registers::DEFAULT_UNIT_ID)]
    unit: u8,
    /// Seed of the simulated room's noise.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Do not log every transaction.
    #[arg(long, short)]
    quiet: bool,
    /// Simulate a house whose root serves the admin page's routes at this
    /// address, for `HEATBUS_ROOT=http://ADDRESS npm run dev` in `admin-page/`.
    #[arg(long, value_name = "ADDRESS")]
    root: Option<String>,
    /// The admin page's password, with --root.
    #[arg(long, default_value = "simulated")]
    password: String,
    /// With --root: these room units never answer, to see the failsafe on
    /// the page (0 the first zone's, as `0,6`).
    #[arg(long, value_name = "UNITS", value_delimiter = ',', requires = "root")]
    silent: Vec<usize>,
    /// With --silent: they answer for this many seconds first, so the root
    /// holds them and the page shows since when they are silent.
    #[arg(long, value_name = "SECONDS", default_value_t = 0, requires = "silent")]
    silent_after: u64,
    /// With --root: these room units answer, and do not believe their room
    /// thermometer (0 the first zone's, as `1,6`).
    #[arg(long, value_name = "UNITS", value_delimiter = ',', requires = "root")]
    wrong_sensor: Vec<usize>,
    /// With --root: three ports more on each coordinator, with nothing
    /// connected to them.
    #[arg(long, requires = "root")]
    spare_ports: bool,
    /// With --root: these room units are in no room, as new ones are (0
    /// the first zone's, as `1,5`): their zones are out of use.
    #[arg(long, value_name = "UNITS", value_delimiter = ',', requires = "root")]
    no_room: Vec<usize>,
    /// With --root: play a release's rollout from the start, the room
    /// units a version behind, for the release's card on the page's Devices.
    #[arg(long, requires = "root")]
    rollout: bool,
    /// With --root: the page the root says it serves, by the files its
    /// entry loads, sorted, a space between two: a page built of others
    /// loads itself again.
    #[arg(long, value_name = "FILES", requires = "root")]
    page: Option<String>,
    /// With --rollout: this room unit fails its trial once, and the
    /// rollout halts until it is tried again from the page.
    #[arg(long, value_name = "UNIT", requires = "rollout")]
    rollout_fails: Option<usize>,
}

fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(address) = &args.root {
        return root(address, &args);
    }
    let mut port = match &args.device {
        Some(dev) => Port::serial(dev, args.baud)?,
        None => Port::pty()?,
    };
    let path = match (&args.link, &args.device) {
        (Some(link), None) => {
            if link.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
                std::fs::remove_file(link)?;
            }
            std::os::unix::fs::symlink(port.name(), link)
                .with_context(|| format!("creating symlink {}", link.display()))?;
            link.clone()
        }
        _ => port.name().to_path_buf(),
    };

    let mut sim = Sim::new(args.unit, args.seed);
    sim.verbose = !args.quiet;
    let sim = Arc::new(Mutex::new(sim));
    let stop = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let log = move |line: String| println!("[{:>9.3}] {line}", started.elapsed().as_secs_f64());

    println!("heatbus room unit simulator, unit {} on {}", args.unit, path.display());
    println!("  try: mbpoll -m rtu -b {} -P none -a {} -0 -1 -r 0 -c 125 {}", args.baud, args.unit, path.display());
    println!("  console: type `help`");

    {
        let (sim, stop) = (sim.clone(), stop.clone());
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if line.trim() == "quit" {
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
                let answer = heatbus_node_sim::lock(&sim).console(&line);
                if !answer.is_empty() {
                    println!("{answer}");
                }
            }
            // EOF on stdin (e.g. run in the background) does not stop the simulator.
        });
    }

    let result = heatbus_node_sim::run(&mut port, &sim, &stop, &log);
    if let (Some(link), None) = (&args.link, &args.device) {
        let _ = std::fs::remove_file(link);
    }
    result
}

/// The simulated house, its root serving the admin page at `address`.
fn root(address: &str, args: &Args) -> Result<()> {
    let simulated = Root::new(args.seed, &args.password)?;
    if let Some(unit) = args.silent.iter().find(|&&unit| unit >= simulated.house.units.len()) {
        bail!("--silent {unit}: the house has no such room unit");
    }
    let mut simulated = simulated;
    if let Some(unit) = args.no_room.iter().find(|&&unit| unit >= simulated.house.units.len()) {
        bail!("--no-room {unit}: the house has no such room unit");
    }
    if args.spare_ports || !args.no_room.is_empty() {
        simulated.house = House::arranged(args.spare_ports, &args.no_room, args.seed);
    }
    for &unit in &args.wrong_sensor {
        if !simulated.house.doubt(unit) {
            bail!("--wrong-sensor {unit}: the house has no such room unit");
        }
    }
    simulated.page.clone_from(&args.page);
    if args.rollout && !simulated.house.play_rollout(args.rollout_fails) {
        bail!("--rollout-fails: the house has no such room unit");
    }
    let root = Arc::new(Mutex::new(simulated));
    let listener = TcpListener::bind(address).with_context(|| format!("listening on {address}"))?;
    let started = Instant::now();
    let quiet = args.quiet;
    let log: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |line: String| {
        if !quiet {
            println!("[{:>9.3}] {line}", started.elapsed().as_secs_f64());
        }
    });
    println!("heatbus simulated house: its root serves the admin page's routes on http://{address}");
    println!("  in admin-page/: HEATBUS_ROOT=http://{address} npm run dev, then http://localhost:5173");
    println!("  the password: {}", args.password);
    {
        let root = root.clone();
        let (mut silent, after) = (args.silent.clone(), Duration::from_secs(args.silent_after));
        std::thread::spawn(move || {
            loop {
                if started.elapsed() >= after {
                    for unit in silent.drain(..) {
                        admin::lock(&root).house.silence(unit);
                    }
                }
                admin::lock(&root).step();
                std::thread::sleep(Duration::from_millis(10));
            }
        });
    }
    admin::serve(&listener, &root, &log)
}
