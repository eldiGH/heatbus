//! heatbus control logic: pure functions and small state machines with **no
//! I/O** (§12.2). Time comes in as plain seconds, measurements as wire
//! units; nothing here reads a clock or a pin. That is what lets the same
//! code run in firmware, in simulators and in a replay of recorded data.
//!
//! | Module | Design |
//! |---|---|
//! | [`setpoint`]: policy clamping, baseline, expiring hold | §9.3, §9.4, §12.3 |
//! | [`time`]: civil dates, weekday, EU daylight saving | §8.1 |
//! | [`levels`]: a room's levels and its week of them | §8.7 |
//! | [`schedule`]: a zone's base | §8.7, §10.4 level 4 |
//! | [`plan`]: what a room unit knows of its zone's week | §8.6, §8.7 |
//! | [`grid`]: the weekly grid of older releases, read into levels | §8.2 |
//! | [`hysteresis`]: Phase 1 regulation | §10.3 |
//! | [`tpi`]: Phase 2 phase-staggered PWM | §10.3, §12.4 |
//! | [`failsafe`]: stale readings, boot gate, staggered switch-on | §10.4 |
//! | [`condensation`]: dew-point floor | §10.5 |
//! | [`min_open`]: minimum open pipe length | §10.6 |
//! | [`actuator`]: open/closed → energise, NC/NO detection | §6.2 |
//!
//! Regulation works in terms of *open*; [`actuator::energise`] turns that
//! into a coil state only at the last layer.
#![cfg_attr(not(test), no_std)]

pub mod actuator;
pub mod condensation;
pub mod failsafe;
pub mod grid;
pub mod hysteresis;
pub mod levels;
pub mod min_open;
pub mod plan;
pub mod schedule;
pub mod setpoint;
pub mod time;
pub mod tpi;

pub use heatbus_protocol::units::{CentiCelsius, CentiPercent, DeciCelsius};
