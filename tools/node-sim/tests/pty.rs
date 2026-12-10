//! End to end through a real pseudo-terminal: a client opens the pty slave,
//! as mbpoll would, and talks Modbus RTU to the simulator.

#![expect(clippy::unwrap_used, reason = "a test: a panic is the test failing")]

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use heatbus_node_sim::sim::Sim;
use heatbus_protocol::Exception;
use heatbus_protocol::master;
use heatbus_protocol::rtu::{Direction, MAX_ADU, Receiver};
use heatbus_registers::room_unit as ru;
use heatbus_serial::Port;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

struct Client {
    file: File,
}

impl Client {
    /// Send a request and wait for one response frame (or time out).
    fn transact(&mut self, request: &[u8]) -> Option<Vec<u8>> {
        self.file.write_all(request).unwrap();
        let mut rx = Receiver::new(Direction::Response);
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut buf = [0u8; 64];
        while Instant::now() < deadline {
            let mut fds = [PollFd::new(self.file.as_fd(), PollFlags::POLLIN)];
            if poll(&mut fds, PollTimeout::from(50u16)).unwrap() == 0 {
                continue;
            }
            let n = self.file.read(&mut buf).unwrap();
            for &b in &buf[..n] {
                if let Some(frame) = rx.push(b) {
                    let adu = frame.expect("valid CRC");
                    let mut v = vec![adu.unit];
                    v.extend_from_slice(adu.pdu);
                    return Some(v);
                }
            }
        }
        None
    }

    fn read(&mut self, start: u16, count: u16) -> Result<Vec<u16>, master::MasterError> {
        let mut req = [0u8; MAX_ADU];
        let n = master::read_holding(1, start, count, &mut req);
        let reply = self.transact(&req[..n]).expect("a reply");
        let adu = heatbus_protocol::rtu::Adu { unit: reply[0], pdu: &reply[1..] };
        master::read_response(adu, 1, count).map(|w| w.iter().collect())
    }

    fn write(&mut self, addr: u16, value: u16) -> Result<(), master::MasterError> {
        let mut req = [0u8; MAX_ADU];
        let n = master::write_single(1, addr, value, &mut req);
        let reply = self.transact(&req[..n]).expect("a reply");
        let adu = heatbus_protocol::rtu::Adu { unit: reply[0], pdu: &reply[1..] };
        master::write_single_response(adu, 1, addr, value)
    }
}

#[test]
fn modbus_over_a_pty() {
    let mut port = Port::pty().unwrap();
    let path = port.name().to_path_buf();
    let sim = Arc::new(Mutex::new(Sim::new(1, 7)));
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let (sim, stop) = (sim.clone(), stop.clone());
        std::thread::spawn(move || heatbus_node_sim::run(&mut port, &sim, &stop, &|_| {}).unwrap())
    };

    let mut client = Client { file: OpenOptions::new().read(true).write(true).open(&path).unwrap() };

    // The whole block in one read.
    let block = client.read(0, 125).unwrap();
    let mut img = ru::Image::default();
    for (i, &w) in (0..).zip(&block) {
        img.set_word(i, w);
    }
    assert_eq!(img.device_type, 2);
    assert!((1900..2200).contains(&img.temp_air), "simulated room ≈ 20.5 °C, got {}", img.temp_air);

    // A baseline write, clamped by a policy written first.
    client.write(ru::SETPOINT_MAX.addr, 220).unwrap();
    client.write(ru::SETPOINT_BASELINE.addr, 250).unwrap();
    let hot = client.read(ru::RANGE_HOT.first, 6).unwrap();
    assert_eq!(hot[1], 220, "effective setpoint in the hot block");

    // Exceptions travel back.
    let err = client.write(ru::SETPOINT_EFFECTIVE.addr, 1).unwrap_err();
    assert_eq!(err.exception(), Some(Exception::IllegalDataAddress));

    // An unknown function code has no known length: silence closes the frame,
    // and the answer is exception 01.
    let mut req = [0u8; 8];
    req[1] = 0x41;
    let n = heatbus_protocol::rtu::seal(&mut req, 1, 1);
    let reply = client.transact(&req[..n]).expect("an exception reply");
    assert_eq!(reply, [1, 0xC1, Exception::IllegalFunction.code()]);

    // Injected faults: a dropped reply is a timeout, a corrupted one never completes.
    sim.lock().unwrap().faults.drop = 1;
    let mut req = [0u8; MAX_ADU];
    let n = master::read_holding(1, 0, 1, &mut req);
    assert_eq!(client.transact(&req[..n]), None);
    assert!(client.read(0, 1).is_ok(), "the next one is answered");

    // Garbage then silence: counted as a bus error, and the link recovers.
    client.file.write_all(&[0x01, 0x03, 0x00]).unwrap();
    std::thread::sleep(heatbus_node_sim::IDLE * 3);
    assert!(client.read(0, 1).is_ok());
    assert!(sim.lock().unwrap().ru.image().error_count >= 1);

    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();
}
