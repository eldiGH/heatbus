//! The master, by-name reads and writes, and the poll session against the
//! simulated room unit on a pseudo-terminal: the path a real adapter takes,
//! minus the wire. Real time, so the poll test takes a few seconds.

#![expect(clippy::unwrap_used, reason = "a test: a panic is the test failing")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use heatbus_modbus_cli::{Device, Master, Session, Step, baseline, read, read_all, wanted, write};
use heatbus_node::poll::commands::Command;
use heatbus_node::poll::writes::Group;
use heatbus_node::poll::{Event, Problem, Request};
use heatbus_node_sim::sim::Sim;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::room_unit as ru;
use heatbus_serial::Port;

/// A simulated room unit serving a pty, with the room's readings pinned so
/// that `change_counter` moves only when the test moves it.
struct Rig {
    sim: Arc<Mutex<Sim>>,
    stop: Arc<AtomicBool>,
    server: Option<JoinHandle<()>>,
    path: PathBuf,
}

impl Rig {
    fn start() -> Rig {
        let mut port = Port::pty().unwrap();
        let path = port.name().to_path_buf();
        let mut sim = Sim::new(1, 3);
        (sim.env.temp, sim.env.rh, sim.env.co2) = (Some(20.5), Some(45.0), Some(650.0));
        sim.tick();
        let sim = Arc::new(Mutex::new(sim));
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let (sim, stop) = (sim.clone(), stop.clone());
            std::thread::spawn(move || heatbus_node_sim::run(&mut port, &sim, &stop, &|_| {}).unwrap())
        };
        Rig { sim, stop, server: Some(server), path }
    }

    fn master(&self) -> Master {
        Master::new(Port::serial(self.path.to_str().unwrap(), 9600).unwrap(), 1, 9600)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(server) = self.server.take() {
            server.join().unwrap();
        }
    }
}

#[test]
fn registers_by_name() {
    let rig = Rig::start();
    let mut m = rig.master();

    let block = read(&mut m, ru::BASE, ru::LEN).unwrap();
    assert_eq!(block.len(), ru::LEN as usize);
    assert_eq!(ru::DEVICE_TYPE.display(u32::from(block[1])).to_string(), "room_unit");
    let unit = Device::find(&mut m, None).unwrap();
    assert_eq!(unit, Device { block: &ru::BLOCK, base: 0 }, "named by its header");
    let shown = read_all(&mut m, &unit).unwrap();
    assert!(shown.iter().any(|&(reg, bits)| reg.addr == ru::SETPOINT_MAX.addr && bits == 300));
    assert!(Device::find(&mut m, Some("1".parse().unwrap())).is_err(), "a room unit has no window");

    // A policy, then a baseline above it: clamped (§12.3).
    write(&mut m, &unit, &["setpoint_max=22".into(), "setpoint_min=18".into()]).unwrap();
    write(&mut m, &unit, &["setpoint_baseline=25".into()]).unwrap();
    assert_eq!(read(&mut m, ru::SETPOINT_EFFECTIVE.addr, 1).unwrap(), [220]);

    // A timed hold in one request, as the coordinator will send it.
    write(&mut m, &unit, &["override_remaining=600".into(), "setpoint_override=21.5".into()]).unwrap();
    assert_eq!(read(&mut m, ru::SETPOINT_EFFECTIVE.addr, 1).unwrap(), [215]);
    assert_eq!(read(&mut m, ru::OVERRIDE_REMAINING.addr, 1).unwrap(), [600]);

    // Signed and scaled.
    write(&mut m, &unit, &["cal_temp_offset=-0.25".into()]).unwrap();
    assert_eq!(read(&mut m, ru::CAL_TEMP_OFFSET.addr, 1).unwrap(), [(-25i16).cast_unsigned()]);

    // The device's answers come back as errors.
    let err = write(&mut m, &unit, &["setpoint_effective=20".into()]).unwrap_err().to_string();
    assert!(err.starts_with("exception 02"), "{err}");
    let err = write(&mut m, &unit, &["setpoint_baseline=40".into()]).unwrap_err().to_string();
    assert!(err.starts_with("exception 03"), "{err}");

    // Mistakes caught before anything is sent.
    let err = write(&mut m, &unit, &["setpoint_min=18".into(), "setpoint_baseline=20".into()]).unwrap_err().to_string();
    assert!(err.contains("adjacent"), "{err}");
    let err = write(&mut m, &unit, &["setpoint_baseline=20.55".into()]).unwrap_err().to_string();
    assert!(err.contains("decimal places"), "{err}");
    assert!(write(&mut m, &unit, &["no_such_register=1".into()]).is_err());
}

/// A master on a pseudo-terminal nobody answers, and its other end.
fn unanswered() -> (Port, Master) {
    let port = Port::pty().unwrap();
    let master = Master::new(Port::serial(port.name().to_str().unwrap(), 9600).unwrap(), 1, 9600);
    (port, master)
}

#[test]
fn through_a_coordinator_only_what_its_window_shows_is_read() {
    use heatbus_registers::coordinator as co;
    let (_port, mut m) = unanswered();
    let below = Device { block: &co::BLOCK, base: co::RANGE_WINDOW.first };
    let err = below.read(&mut m, co::ZONE.addr, 1).unwrap_err().to_string();
    assert!(err.contains("own port"), "the coordinator's own register, not the device's: {err}");
    let err = below.read(&mut m, 124, 2).unwrap_err().to_string();
    assert!(err.contains("own port"), "{err}");
    let err = below.read(&mut m, 123, 2).unwrap_err().to_string();
    assert!(err.contains("no reply"), "asked for: {err}");
}

/// Run the session until `until_ms`, collecting its steps.
fn run_until(s: &mut Session, until_ms: u64, steps: &mut Vec<Step>) {
    while s.now_ms() < until_ms {
        let wait = Duration::from_millis((until_ms - s.now_ms()).min(100));
        if let Some(step) = s.step(wait).unwrap() {
            steps.push(step);
        }
    }
}

fn reads(steps: &[Step]) -> Vec<(Request, Option<Problem>)> {
    steps.iter().map(|s| (s.request, s.problem)).collect()
}

#[test]
fn the_poll_loop_follows_the_simulated_room_unit() {
    let rig = Rig::start();
    let mut s = Session::new(rig.master());
    let mut steps = Vec::new();

    // First contact: the header and the full block in the first cycle.
    run_until(&mut s, 1_500, &mut steps);
    assert_eq!(reads(&steps), [(Request::Header, None), (Request::Full, None), (Request::Hot, None)]);
    assert_eq!(steps[1].event, Some(Event::Online));
    assert!(steps[1].changes.iter().any(|c| c.reg.name == "protocol_version" && c.old.is_none()));

    // The knob: the hot read sees change_counter move, and the full read follows at once.
    rig.sim.lock().unwrap().ru.apply_local(DeciCelsius(230));
    steps.clear();
    run_until(&mut s, 2_500, &mut steps);
    assert_eq!(reads(&steps), [(Request::Hot, None), (Request::Full, None)]);
    assert!(steps[1].at_ms - steps[0].at_ms < 100, "in the same cycle");
    assert!(steps[0].changes.iter().any(|c| c.reg.name == "setpoint_effective" && c.new == 230));
    assert_eq!(s.poller.word(ru::SETPOINT_EFFECTIVE.addr), Some(230));

    // A lost reply, then a damaged one: each retried at once within its cycle.
    rig.sim.lock().unwrap().faults.drop = 1;
    steps.clear();
    run_until(&mut s, 3_500, &mut steps);
    assert_eq!(reads(&steps), [(Request::Hot, Some(Problem::Timeout)), (Request::Hot, None)]);
    rig.sim.lock().unwrap().faults.corrupt = 1;
    steps.clear();
    run_until(&mut s, 4_500, &mut steps);
    assert_eq!(reads(&steps), [(Request::Hot, Some(Problem::Crc)), (Request::Hot, None)]);

    let c = s.poller.counters();
    assert_eq!((c.polls, c.failed_polls, c.retries, c.timeouts, c.crc_errors), (5, 0, 2, 1, 1));
    assert!(!s.poller.is_stale());
}

#[test]
fn the_poll_loop_writes_what_it_keeps() {
    let rig = Rig::start();
    let mut s = Session::new(rig.master());
    s.poller.want(wanted(&["language=english".into(), "setpoint_max=24".into()]).unwrap()).unwrap();
    let mut steps = Vec::new();

    // First contact, the writes, and the full read that shows them, in one cycle.
    run_until(&mut s, 900, &mut steps);
    let groups: Vec<_> = steps
        .iter()
        .map(|s| match s.request {
            Request::Write(w) => Some(w.group),
            _ => None,
        })
        .collect();
    assert_eq!(groups, [None, None, Some(Group::Policy), Some(Group::Appearance), None]);
    assert!(steps.iter().all(|s| s.problem.is_none() && s.event.is_none_or(|e| e == Event::Online)));
    assert_eq!(s.poller.word(ru::LANGUAGE.addr), Some(1));
    assert_eq!(s.poller.word(ru::SETPOINT_MAX.addr), Some(240));
    assert!(s.poller.pending(s.now_ms()).is_empty());
    assert_eq!(rig.sim.lock().unwrap().ru.appearance().language.raw(), 1);
}

#[test]
fn the_poll_loop_passes_a_setpoint_on_once() {
    let rig = Rig::start();
    let mut s = Session::new(rig.master());
    s.poller.command(baseline("23.5").unwrap()).unwrap();
    let mut steps = Vec::new();

    // First contact, the command, and the full read that shows it, in one cycle.
    run_until(&mut s, 900, &mut steps);
    let requests: Vec<_> = steps.iter().map(|s| s.request).collect();
    assert_eq!(
        requests,
        [Request::Header, Request::Full, Request::Command(Command::Baseline(DeciCelsius(235))), Request::Full]
    );
    assert_eq!(s.poller.word(ru::SETPOINT_BASELINE.addr), Some(235));
    assert!(s.poller.pending(s.now_ms()).is_empty());

    // The wall changes it: the unit's now, and not written back.
    rig.sim.lock().unwrap().ru.apply_local(DeciCelsius(200));
    run_until(&mut s, 2_900, &mut steps);
    assert!(steps.iter().filter(|s| matches!(s.request, Request::Command(_))).count() == 1);
    assert_eq!(s.poller.word(ru::SETPOINT_BASELINE.addr), Some(200));
}
