//! A simulated heatbus room unit (§12.6): the firmware's own `RoomUnit`
//! model behind a pseudo-terminal or a real serial port, so a coordinator
//! or any Modbus master (mbpoll, libmodbus) can be developed and tested
//! without hardware; and a simulated house ([`house`]) whose root serves
//! the admin page's routes ([`admin`]), so the page can be designed without
//! a board.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use heatbus_protocol::rtu::{Adu, Direction, FrameError, MAX_ADU, Receiver};

pub mod admin;
pub mod broker;
pub mod env;
pub mod house;
pub mod sim;
pub mod wifi;

use heatbus_serial::Port;
use sim::Sim;

/// Silence after which a partial frame is dropped. Generous: a USB adapter
/// can hold bytes back for its 16 ms latency timer, and polls are a second apart.
pub const IDLE: Duration = Duration::from_millis(50);

/// Serve `port` until `stop` is set. Log lines go to `log`.
pub fn run(port: &mut Port, sim: &Mutex<Sim>, stop: &AtomicBool, log: &(dyn Fn(String) + Sync)) -> Result<()> {
    let mut rx = Receiver::new(Direction::Request);
    let mut buf = [0u8; 256];
    let mut out = [0u8; MAX_ADU];
    let mut next_tick = Instant::now() + Duration::from_secs(1);

    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= next_tick {
            lock(sim).tick().into_iter().for_each(log);
            next_tick += Duration::from_secs(1);
            continue;
        }
        let wait = if rx.in_frame() { IDLE } else { (next_tick - now).min(Duration::from_millis(100)) };
        let n = port.read_timeout(&mut buf, wait)?;
        if n == 0 {
            // Silence ends a frame of unknown length, or drops a truncated one.
            if rx.in_frame()
                && let Some(result) = rx.idle()
            {
                frame(result, &mut lock(sim), port, &mut out, log)?;
            }
            continue;
        }
        for &byte in &buf[..n] {
            if let Some(result) = rx.push(byte) {
                frame(result, &mut lock(sim), port, &mut out, log)?;
            }
        }
    }
    Ok(())
}

/// The simulator, shared with the console. A thread that panicked holding
/// it left a unit that is still whole (each change is one call), so it
/// carries on.
pub fn lock(sim: &Mutex<Sim>) -> std::sync::MutexGuard<'_, Sim> {
    sim.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One received frame, or the reason one was dropped.
fn frame(
    result: Result<Adu<'_>, FrameError>,
    sim: &mut Sim,
    port: &mut Port,
    out: &mut [u8; MAX_ADU],
    log: &(dyn Fn(String) + Sync),
) -> Result<()> {
    match result {
        Ok(adu) => {
            let reply = sim.handle(adu, out);
            if let Some(line) = reply.log {
                log(line);
            }
            if let Some(len) = reply.len {
                std::thread::sleep(reply.delay);
                port.write_all(&out[..len])?;
            }
            if let Some(line) = sim.after_reply() {
                log(line);
            }
        }
        Err(e) => {
            if let Some(line) = sim.bus_error(e) {
                log(line);
            }
        }
    }
    Ok(())
}
