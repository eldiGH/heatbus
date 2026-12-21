//! When a coordinator offers an image to a device below it, and when
//! the device boots it (§12.7): releases spread down the tree by
//! themselves, with safeguards.
//!
//! A device is sent the image when
//! - its `fw_version` differs from the image's, older or newer, so that a
//!   root rolled back rolls the house back the same way;
//! - the device has not failed this image before. A failure halts the
//!   rollout (owner, 16.12.2026: halt and alert): nothing more is offered
//!   or booted below this coordinator, `update_failed` is raised, and the
//!   coordinators above, seeing it in its hot block, halt too
//!   ([`Rollout::halt`]); the root's halt travels down every branch as a
//!   pause. Until `rollout_retry` changes ([`Rollout::retry`]) or the
//!   coordinator restarts, as into the next release, which a child's failure
//!   of the one before does not halt. A transfer cut off because the device stopped
//!   answering, or put off by the device's own trial, is no failure of the
//!   image: it is tried again after [`RETRY_MS`], without a halt. Each
//!   port's device is a device of its own, and so is its image: a room
//!   unit's on one port, on another, where a child coordinator is, the
//!   coordinator's own, or a newer one it holds and does not run yet.
//! - [`SETTLE_MS`] have passed since the last offer to it ended, so the
//!   mirror shows what the device now runs; a sender that finds the device already
//!   at the version ends at once ([`Outcome::Current`]);
//! - the rollout is not paused (`rollout_pause`, §12.7's pause from HA).
//!
//! Sending is no risk, as the device only holds the image, `ready`, and runs
//! its old one: so a coordinator sends while it runs its own release on
//! trial, and passes on an image it holds itself, not booted yet, so that
//! the release reaches every level while the root tries it (owner,
//! 16.12.2026). The device boots it only on the go ([`Rollout::may_apply`],
//! [`go`]): the root's, once the root has confirmed the release, which each
//! coordinator keeps on its children (`rollout_go`), so the whole tree
//! boots the release within seconds of the root's confirmation, siblings
//! together, and each device then runs its own trial, confirming only once
//! it has run healthily for most of it (`heatbus_rp::update`). A device
//! that returns to its old image halts the rollout as above. A pause stops
//! transfers starting and holds the go back; a transfer under way goes on
//! to its end.
//!
//! Each port runs its own [`super::sender::Sender`], so the devices of a
//! coordinator's ports are sent the image together and boot it together.
//! Where it stands is shown on the coordinator's rollout page ([`View`],
//! §5.7 0x0800), so the admin panel can show what the rollout waits for.

use heatbus_protocol::path::Path;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{RolloutOutcome, RolloutState, UpdateError};

use super::sender::{Outcome, SendError};
use crate::poll::child::ChildPoller;

/// How long after an offer ends before the device is offered the image
/// again: the mirror's `fw_version` is the version before the update until
/// the next full read, which comes within the poller's 30 s.
pub const SETTLE_MS: u64 = 60 * 1000;

/// How long a device whose transfer was cut off (it stopped answering, or
/// ran a trial of its own) waits before it is offered the image again.
pub const RETRY_MS: u64 = 10 * 60 * 1000;

/// How long a device's version may stay unknown before the rollout stops
/// waiting for it ([`RolloutState::Settling`]) and counts it done: longer
/// than a restart takes, a trial's included, so a device that took the
/// image is waited for, and one that is gone does not hold the rollout up
/// for good. It cannot be offered the image anyway, and its link's failure
/// shows in `error_flags` (`port_link`).
pub const UNKNOWN_MS: u64 = 2 * 60 * 1000;

/// The ports a coordinator can have: a hop is 4 bits, and 0 ends a path.
const PORTS: usize = 16;

/// The image for one port's device, and how that device took it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
struct Aim {
    /// The image's `fw_version`.
    version: u16,
    /// The device failed it: not offered it again until a retry.
    failed: bool,
    /// Why the last offer of it to the device failed, or was cut off.
    error: UpdateError,
    /// Offered it no sooner, in ms since the coordinator's boot: an offer
    /// ended, and the mirror is to show what the device now runs, or the
    /// transfer was cut off.
    not_before_ms: u64,
    /// Since when the device's version is not known, in ms since the
    /// coordinator's boot ([`UNKNOWN_MS`]).
    unknown_since_ms: Option<u64>,
}

impl Aim {
    /// An image not offered yet.
    const fn new(version: u16) -> Aim {
        Aim { version, failed: false, error: UpdateError::None, not_before_ms: 0, unknown_since_ms: None }
    }
}

/// The rollout of a coordinator's release to the devices on its ports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Rollout {
    /// Each port's image, by its number.
    aims: [Aim; PORTS],
    /// Whether a device at or below this coordinator failed the image.
    halted: bool,
    /// `rollout_retry` when last taken.
    retry: u16,
    /// Why the last offer failed, where the device said.
    error: UpdateError,
    /// How the last offer ended.
    last: RolloutOutcome,
    /// The device of the last offer.
    device: Path,
}

/// An offer under way, for the rollout page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Sending {
    /// The bytes the device has.
    pub sent: u32,
    /// The image's size.
    pub size: u32,
    /// Whether the device holds the whole image until it may boot it.
    pub held: bool,
}

/// What the coordinator shows of its rollout, on its rollout page: while a
/// device holds the image, [`RolloutState::Holding`] at 100 %.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct View {
    /// What it does, or waits for.
    pub state: RolloutState,
    /// The image's `fw_version`; 0 where it carries none.
    pub version: u16,
    /// How the last offer ended.
    pub outcome: RolloutOutcome,
    /// The device of the offer under way, or of the last one.
    pub device: Path,
    /// How much of the image the device has, %, while one is sent.
    pub progress_pct: Option<u16>,
    /// Why the last offer failed.
    pub error: UpdateError,
    /// Why the last offer to this port's device failed, or was cut off.
    pub port_error: UpdateError,
    /// Whether this port's device failed the image, and is not offered it
    /// again until a retry.
    pub failed: bool,
}

impl View {
    /// A coordinator that carries no image.
    pub const NONE: View = View {
        state: RolloutState::None,
        version: 0,
        outcome: RolloutOutcome::None,
        device: Path::HERE,
        progress_pct: None,
        error: UpdateError::None,
        port_error: UpdateError::None,
        failed: false,
    };
}

/// What one port's rollout does, as a coordinator's own block shows it
/// ([`Summary`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct OnPort {
    /// What it does, or waits for; [`RolloutState::None`] for a port with
    /// no device the release is for.
    pub state: RolloutState,
    /// Whether its device failed the image.
    pub failed: bool,
    /// Why it did, or, where it did not, why the last offer to it was cut
    /// off ([`UpdateError::CutOff`]).
    pub error: UpdateError,
    /// How much of the image its device has, %, while the state is
    /// [`RolloutState::Sending`] or [`RolloutState::Holding`].
    pub progress_pct: Option<u8>,
}

impl OnPort {
    /// A port with no device the release is for.
    pub const NONE: OnPort =
        OnPort { state: RolloutState::None, failed: false, error: UpdateError::None, progress_pct: None };

    /// What `view` shows of its port.
    fn of(view: &View) -> OnPort {
        let shown = matches!(view.state, RolloutState::Sending | RolloutState::Holding);
        let pct = view.progress_pct.filter(|_| shown).map(|pct| u8::try_from(pct.min(100)).unwrap_or(100));
        OnPort { state: view.state, failed: view.failed, error: view.port_error, progress_pct: pct }
    }
}

/// What every port's rollout does at once (`rollouts_state_1_8` to
/// `rollouts_progress_13_15`, `rollouts_error_1_8` and
/// `rollouts_error_9_15`; a proposal, 21.12.2026): in the block a
/// parent mirrors, so the root holds every coordinator's, where the
/// rollout page shows one port and lies outside that block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary(pub [OnPort; Summary::PORTS]);

/// How many registers the states and the progress take, from
/// [`Summary::FIRST`]; the errors lie apart.
const PROGRESS_END: usize = 12;

/// The bit of a port's nibble that says its device failed the image; the
/// rest is its [`RolloutState`].
const FAILED: u16 = 0b1000;

const _: () = {
    let mut i = 0;
    while i < RolloutState::DEF.values.len() {
        assert!(RolloutState::DEF.values[i].value < FAILED, "a state fits three bits of its port's nibble");
        i += 1;
    }
    let mut i = 0;
    while i < UpdateError::DEF.values.len() {
        assert!(UpdateError::DEF.values[i].value <= 0xF, "an error fits its port's nibble");
        i += 1;
    }
    assert!(co::ROLLOUTS_ERROR_9_15.addr == co::ROLLOUTS_ERROR_1_8.addr + 2, "the errors' registers follow each other");
    assert!(
        co::ROLLOUTS_STATE_9_15.addr == Summary::FIRST + 2
            && co::ROLLOUTS_PROGRESS_1_4.addr == Summary::FIRST + 4
            && co::ROLLOUTS_PROGRESS_5_8.addr == Summary::FIRST + 6
            && co::ROLLOUTS_PROGRESS_9_12.addr == Summary::FIRST + 8
            && co::ROLLOUTS_PROGRESS_13_15.addr == Summary::FIRST + 10,
        "the summary's registers follow each other"
    );
};

impl Summary {
    /// The ports it has room for: a hop is 4 bits, and 0 ends a path.
    pub const PORTS: usize = PORTS - 1;
    /// Its first register.
    const FIRST: u16 = co::ROLLOUTS_STATE_1_8.addr;
    /// How many registers it takes, in two stretches ([`Summary::addr`]).
    pub const WORDS: usize = PROGRESS_END + 4;

    /// The address of its word `i`: the states and the progress from
    /// `rollouts_state_1_8` on, then the errors.
    #[expect(clippy::cast_possible_truncation, reason = "below WORDS")]
    const fn addr(i: usize) -> u16 {
        if i < PROGRESS_END {
            Summary::FIRST + i as u16
        } else {
            co::ROLLOUTS_ERROR_1_8.addr + (i - PROGRESS_END) as u16
        }
    }

    /// The register at `addr`, where it is one of the summary's.
    pub fn word(&self, addr: u16) -> Option<u16> {
        (0..Summary::WORDS).find(|&i| Summary::addr(i) == addr).map(|i| self.words()[i])
    }

    /// The summary as `word` reads its registers, by address: a parent's
    /// mirror of a child.
    pub fn read(word: impl Fn(u16) -> u16) -> Summary {
        Summary::from_words(core::array::from_fn(|i| word(Summary::addr(i))))
    }

    /// What `views` show, port 1's first.
    pub fn of(views: &[View]) -> Summary {
        let mut ports = [OnPort::NONE; Summary::PORTS];
        for (port, view) in ports.iter_mut().zip(views) {
            *port = OnPort::of(view);
        }
        Summary(ports)
    }

    /// As its registers show it: the states a nibble a port, the progress
    /// a byte a port, then the errors a nibble a port, each 32-bit value's
    /// first port in its least significant end.
    pub fn words(&self) -> [u16; Summary::WORDS] {
        let mut words = [0; Summary::WORDS];
        for (i, port) in self.0.iter().enumerate() {
            let nibble = port.state.raw() | if port.failed { FAILED } else { 0 };
            // Four ports a word, the later 32-bit value's high word first.
            words[(i / 8) * 2 + 1 - (i % 8) / 4] |= nibble << (4 * (i % 4));
            let pct = u16::from(port.progress_pct.unwrap_or(0));
            words[4 + (i / 4) * 2 + 1 - (i % 4) / 2] |= pct << (8 * (i % 2));
            words[PROGRESS_END + (i / 8) * 2 + 1 - (i % 8) / 4] |= port.error.raw() << (4 * (i % 4));
        }
        words
    }

    /// The summary its registers hold: what a parent's mirror of them
    /// shows. A state or an error this build does not know reads as none.
    fn from_words(words: [u16; Summary::WORDS]) -> Summary {
        let mut ports = [OnPort::NONE; Summary::PORTS];
        for (i, port) in ports.iter_mut().enumerate() {
            let nibble = words[(i / 8) * 2 + 1 - (i % 8) / 4] >> (4 * (i % 4)) & 0xF;
            let state = RolloutState::from_raw(nibble & !FAILED).unwrap_or(RolloutState::None);
            let pct = words[4 + (i / 4) * 2 + 1 - (i % 4) / 2] >> (8 * (i % 2)) & 0xFF;
            let shown = matches!(state, RolloutState::Sending | RolloutState::Holding);
            let error = words[PROGRESS_END + (i / 8) * 2 + 1 - (i % 8) / 4] >> (4 * (i % 4)) & 0xF;
            *port = OnPort {
                state,
                failed: nibble & FAILED != 0,
                error: UpdateError::from_raw(error).unwrap_or(UpdateError::None),
                progress_pct: u8::try_from(pct).ok().filter(|_| shown),
            };
        }
        Summary(ports)
    }
}

impl Rollout {
    /// The rollout of a release of `fw_version` `version`.
    pub const fn new(version: u16) -> Rollout {
        Rollout {
            aims: [Aim::new(version); PORTS],
            halted: false,
            retry: 0,
            error: UpdateError::None,
            last: RolloutOutcome::None,
            device: Path::HERE,
        }
    }

    /// Aim at the image of `fw_version` `version` on `port`, whose device
    /// runs `running` (`None` while it is not known), at `now_ms`: where
    /// it is another image, as when the coordinator came to hold a newer
    /// one than it runs, whether the port's device failed the old one, and
    /// when, is forgotten. A halt stays. On every pass.
    pub const fn aim(&mut self, now_ms: u64, port: u8, version: u16, running: Option<u16>) {
        let aim = &mut self.aims[index(port)];
        if version != aim.version {
            *aim = Aim::new(version);
        }
        aim.unknown_since_ms = match (running, aim.unknown_since_ms) {
            (Some(_), _) => None,
            (None, Some(since)) => Some(since),
            (None, None) => Some(now_ms),
        };
    }

    /// The `fw_version` of the image for `port`'s device.
    pub const fn version(&self, port: u8) -> u16 {
        self.aims[index(port)].version
    }

    /// Whether the device on `port` that holds the image may boot it, on
    /// the go `go` (the `fw_version` that may be booted, 0 for none:
    /// [`go`]), the rollout `paused` or not.
    pub const fn may_apply(&self, port: u8, go: u16, paused: bool) -> bool {
        !paused && !self.halted && go != 0 && go == self.version(port)
    }

    /// Whether the rollout is halted: a device at or below this coordinator
    /// failed the image.
    pub const fn halted(&self) -> bool {
        self.halted
    }

    /// Halt the rollout: a child coordinator shows `update_failed`.
    pub const fn halt(&mut self) {
        self.halted = true;
    }

    /// Take `rollout_retry`: where it changed, lift the halt and forget
    /// which devices failed, so they are offered the image again. A 0 is a
    /// parent that restarted, its counter in RAM, and asks for nothing.
    pub fn retry(&mut self, retry: u16) {
        let before = core::mem::replace(&mut self.retry, retry);
        if retry != before && retry != 0 {
            self.halted = false;
            self.aims = self.aims.map(|aim| Aim::new(aim.version));
        }
    }

    /// Keep the rollout on the child coordinator on a port, and halt with
    /// it (§12.7): a failure below the child halts this rollout too; this
    /// coordinator's pause (`paused`) or halt, its `rollout_retry` and its
    /// go go down to the child. A child that runs another version than this
    /// coordinator's `release` failed that one, and is to be sent this. On
    /// every pass, after [`Rollout::retry`].
    pub fn keep_below(&mut self, child: &mut ChildPoller, release: u16, paused: bool, retry: u16, go: u16) {
        // First what is wanted, the retry counter with it: the child's flag
        // counts only against the counter the child has, so a retry that
        // has yet to reach it is not answered with the failure before.
        child.want_rollout(paused || self.halted, retry, go);
        let runs = child.own().map(|own| own[usize::from(co::FW_VERSION.addr)]);
        if child.update_failed() && runs == Some(release) {
            self.halt();
            child.want_rollout(true, retry, go);
        }
    }

    /// Whether to send the image now, at `now_ms` since the coordinator's
    /// boot, to the device on `port` that runs `running` (`None` while it
    /// is not known), the rollout `paused` or not.
    pub const fn offer(&self, now_ms: u64, port: u8, running: Option<u16>, paused: bool) -> bool {
        matches!(self.waits(now_ms, port, running, paused), RolloutState::Sending)
    }

    /// What the rollout waits for, or [`RolloutState::Sending`] where it
    /// would offer the image now.
    const fn waits(&self, now_ms: u64, port: u8, running: Option<u16>, paused: bool) -> RolloutState {
        let aim = &self.aims[index(port)];
        match running {
            _ if self.halted => RolloutState::Halted,
            Some(running) if running != aim.version && !aim.failed => {
                if paused {
                    RolloutState::Paused
                } else if now_ms < aim.not_before_ms {
                    RolloutState::Settling
                } else {
                    RolloutState::Sending
                }
            }
            // Not known: the device is not read yet, restarts, or its link
            // failed. Waited for, up to `UNKNOWN_MS`.
            None if !aim.failed && !paused && !unknown_too_long(aim, now_ms) => RolloutState::Settling,
            _ if paused => RolloutState::Paused,
            _ => RolloutState::Done,
        }
    }

    /// An offer to the device at `device` starts: why the one before
    /// failed no longer matters.
    pub const fn started(&mut self, device: Path) {
        self.device = device;
        if let Some(port) = device.first() {
            self.aims[index(port)].error = UpdateError::None;
        }
    }

    /// The offer to the device at `device` ended with `outcome` at
    /// `now_ms`: a failure of the image halts the rollout; a transfer cut
    /// off waits [`RETRY_MS`], a device still on trial of an earlier image
    /// only [`SETTLE_MS`], as a trial lasts no longer. The device is named, as each port runs its
    /// own offer, so another may have started since.
    pub const fn ended(&mut self, now_ms: u64, device: Path, outcome: Outcome) {
        self.device = device;
        let error = why(outcome);
        let cut_off = matches!(error, UpdateError::CutOff);
        let put_off = cut_off || matches!(error, UpdateError::OnTrial);
        let failed = !put_off && !matches!(outcome, Outcome::Confirmed | Outcome::Current);
        self.halted |= failed;
        if let Some(port) = device.first() {
            let aim = &mut self.aims[index(port)];
            aim.not_before_ms = now_ms + if cut_off { RETRY_MS } else { SETTLE_MS };
            aim.failed |= failed;
            aim.error = error;
        }
        self.error = error;
        self.last = match outcome {
            Outcome::Confirmed => RolloutOutcome::Confirmed,
            Outcome::Current => RolloutOutcome::Current,
            Outcome::RolledBack(_) => RolloutOutcome::RolledBack,
            Outcome::Failed(_) => RolloutOutcome::Failed,
        };
    }

    /// Where it stands at `now_ms`, as [`Rollout::offer`] takes its
    /// arguments, with `sending` while an offer is under way.
    pub fn view(&self, now_ms: u64, port: u8, running: Option<u16>, paused: bool, sending: Option<Sending>) -> View {
        let progress_pct = sending.map(|s| {
            let pct = u64::from(s.sent) * 100 / u64::from(s.size.max(1));
            u16::try_from(pct.min(100)).unwrap_or(100)
        });
        View {
            state: match sending {
                Some(Sending { held: true, .. }) if self.halted => RolloutState::Halted,
                Some(Sending { held: true, .. }) if paused => RolloutState::Paused,
                Some(Sending { held: true, .. }) => RolloutState::Holding,
                Some(_) => RolloutState::Sending,
                None => self.waits(now_ms, port, running, paused),
            },
            version: self.version(port),
            outcome: self.last,
            device: self.device,
            progress_pct,
            error: self.error,
            port_error: self.aims[index(port)].error,
            failed: self.failed(port),
        }
    }

    /// Whether the device on `port` failed the image.
    pub const fn failed(&self, port: u8) -> bool {
        self.aims[index(port)].failed
    }
}

/// Why the offer that ended with `outcome` failed or was cut off, as
/// `rollout_error` tells it: what the device said, else what its parent saw.
const fn why(outcome: Outcome) -> UpdateError {
    match outcome {
        Outcome::Confirmed | Outcome::Current => UpdateError::None,
        Outcome::RolledBack(UpdateError::None) => UpdateError::TrialLost,
        Outcome::RolledBack(why) => why,
        Outcome::Failed(e) => match e {
            SendError::Unreachable(_) | SendError::Busy => UpdateError::CutOff,
            SendError::OnTrial => UpdateError::OnTrial,
            SendError::Unconfirmed => UpdateError::Silent,
            SendError::Failed(UpdateError::None)
            | SendError::NotUpdatable
            | SendError::TooLarge(_)
            | SendError::Refused(_) => UpdateError::Refused,
            SendError::Failed(why) => why,
        },
    }
}

/// Whether the device `aim` is for has not been known for [`UNKNOWN_MS`]
/// at `now_ms`.
const fn unknown_too_long(aim: &Aim, now_ms: u64) -> bool {
    match aim.unknown_since_ms {
        Some(since) => now_ms.saturating_sub(since) >= UNKNOWN_MS,
        None => false,
    }
}

/// Where `port` is in [`Rollout`]'s `aims`: a port is a hop, of 4 bits.
const fn index(port: u8) -> usize {
    port as usize % PORTS
}

/// The go a coordinator acts on and keeps on its children (`rollout_go`):
/// its parent's, `parent`, where it gave one (not 0); else its own release,
/// `running`, once it has `confirmed` it, so a root's confirmation is the
/// go for the whole tree; else none (0).
pub const fn go(parent: u16, running: u16, confirmed: bool) -> u16 {
    if parent != 0 {
        parent
    } else if confirmed {
        running
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::sender::SendError;

    fn port(p: u8) -> Path {
        Path::from_hops(&[p]).unwrap()
    }

    #[test]
    fn the_summary_reads_back_from_its_registers() {
        let mut ports = [OnPort::NONE; Summary::PORTS];
        let on = |state, progress_pct| OnPort { state, progress_pct, ..OnPort::NONE };
        ports[0] = on(RolloutState::Sending, Some(40));
        ports[1] = OnPort { failed: true, error: UpdateError::TrialReset, ..on(RolloutState::Done, None) };
        ports[3] = OnPort { error: UpdateError::CutOff, ..OnPort::NONE };
        ports[4] = on(RolloutState::Holding, Some(100));
        ports[8] = OnPort { failed: true, error: UpdateError::Silent, ..on(RolloutState::Halted, None) };
        ports[14] = on(RolloutState::Sending, Some(7));
        let words = Summary(ports).words();
        // Port 1 in the least significant nibble and byte of each value,
        // whose high word comes first.
        assert_eq!(words[..4], [0x0003, 0x0095, 0x0500, 0x000F]);
        assert_eq!(words[4..12], [0, 40, 0, 100, 0, 0, 7, 0]);
        assert_eq!(words[12..], [0, 0x9070, 0, 0x000A], "why, a nibble a port");
        let read = |addr| Summary(ports).word(addr).expect("one of its registers");
        assert_eq!(Summary::read(read), Summary(ports), "by its addresses");
        assert_eq!(Summary(ports).word(co::ROLLOUTS_ERROR_9_15.addr + 1), Some(0x000A));
        assert_eq!(Summary(ports).word(co::ROLLOUTS_VERSION.addr), None);
        assert_eq!(Summary::from_words(words), Summary(ports));
        assert_eq!(Summary::from_words([0; Summary::WORDS]), Summary([OnPort::NONE; Summary::PORTS]), "an older build");
    }

    #[test]
    fn a_ports_view_says_that_its_device_failed_and_shows_progress_only_while_sent() {
        let mut r = Rollout::new(0x0102);
        r.ended(1_000, port(2), Outcome::RolledBack(UpdateError::TrialPort));
        let failed = r.view(2_000, 2, Some(0x0101), false, None);
        assert!(failed.failed && !r.view(2_000, 1, Some(0x0101), false, None).failed);
        let summary = Summary::of(&[r.view(2_000, 1, Some(0x0101), false, None), failed]);
        assert_eq!(summary.0[0], OnPort { state: RolloutState::Halted, ..OnPort::NONE });
        let error = UpdateError::TrialPort;
        assert_eq!(summary.0[1], OnPort { state: RolloutState::Halted, failed: true, error, progress_pct: None });
        let r = Rollout::new(0x0102);
        let sending = r.view(2_000, 1, Some(0x0101), false, Some(Sending { sent: 50, size: 200, held: false }));
        assert_eq!(Summary::of(&[sending]).0[0].progress_pct, Some(25));
    }

    #[test]
    fn an_image_is_sent_at_once_and_booted_on_the_go() {
        let r = Rollout::new(0x0102);
        assert!(r.offer(0, 1, Some(0x0101), false), "older, sent at once");
        assert!(r.offer(0, 1, Some(0x0103), false), "newer: a rollback spreads too");
        assert!(!r.offer(0, 1, Some(0x0102), false), "the same");
        assert!(!r.offer(0, 1, None, false), "not known yet");
        assert!(!r.may_apply(1, 0, false), "no go");
        assert!(!r.may_apply(1, 0x0101, false), "the go of another version");
        assert!(r.may_apply(1, 0x0102, false));
        assert!(!r.may_apply(1, 0x0102, true), "nor while paused");
    }

    #[test]
    fn the_go_is_the_parents_else_the_coordinators_own_confirmed_release() {
        assert_eq!(go(0x0102, 0x0101, true), 0x0102, "the parent's, though this one runs another");
        assert_eq!(go(0x0102, 0x0102, false), 0x0102, "the parent's, while this one tries it");
        assert_eq!(go(0, 0x0102, true), 0x0102, "a root that confirmed its release");
        assert_eq!(go(0, 0x0102, false), 0, "a root on trial: none");
    }

    #[test]
    fn a_new_image_forgets_which_devices_failed_the_old_one_but_not_the_halt() {
        let mut r = Rollout::new(0x0102);
        r.started(port(1));
        r.ended(1_000, port(1), Outcome::Failed(SendError::Unreachable(crate::poll::Failure::Timeout)));
        assert!(!r.offer(2_000, 1, Some(0x0101), false), "waits to try again");
        r.aim(0, 1, 0x0103, None);
        assert_eq!(r.version(1), 0x0103);
        assert!(r.offer(2_000, 1, Some(0x0101), false), "a new image: at once");
        r.started(port(1));
        r.ended(3_000, port(1), Outcome::RolledBack(UpdateError::TrialReset));
        r.aim(0, 1, 0x0104, None);
        assert!(r.halted() && !r.failed(1), "the halt waits for a retry");
    }

    #[test]
    fn ports_with_different_images_keep_their_own_failures_and_waits() {
        // The coordinator holds 0x0103 for the child on port 1, and still
        // runs 0x0102, whose room unit's image is for the unit on port 2.
        let mut r = Rollout::new(0x0102);
        let pass = |r: &mut Rollout| {
            r.aim(0, 1, 0x0103, None);
            r.aim(0, 2, 0x0102, None);
        };
        pass(&mut r);
        assert!(r.offer(0, 1, Some(0x0102), false) && !r.offer(0, 2, Some(0x0102), false));
        r.ended(0, port(1), Outcome::Failed(SendError::Unreachable(crate::poll::Failure::Timeout)));
        pass(&mut r);
        assert!(!r.offer(RETRY_MS - 1, 1, Some(0x0102), false), "waits, though port 2 aims at another");
        assert!(r.offer(RETRY_MS, 1, Some(0x0102), false));
        r.ended(RETRY_MS, port(1), Outcome::RolledBack(UpdateError::TrialReset));
        pass(&mut r);
        assert!(r.failed(1) && !r.failed(2));
        assert_eq!((r.version(1), r.version(2)), (0x0103, 0x0102));
        r.retry(1);
        assert!(r.may_apply(1, 0x0103, false) && !r.may_apply(2, 0x0103, false));
    }

    #[test]
    fn a_device_that_failed_the_image_halts_the_rollout_until_a_retry() {
        let after = SETTLE_MS;
        for outcome in [Outcome::RolledBack(UpdateError::TrialPort), Outcome::Failed(SendError::NotUpdatable)] {
            let mut r = Rollout::new(0x0102);
            r.started(port(1));
            r.ended(0, port(1), outcome);
            assert!(r.failed(1) && !r.failed(2) && r.halted());
            assert!(!r.offer(after, 2, Some(0x0101), false), "halted: no other port's either");
            assert!(!r.may_apply(1, 0x0102, false), "nor does a held image boot");
            assert_eq!(r.view(after, 2, Some(0x0101), false, None).state, RolloutState::Halted);
            r.retry(0);
            assert!(r.halted(), "the counter as it was: nothing changes");
            r.retry(1);
            assert!(!r.halted() && !r.failed(1));
            assert!(r.offer(after, 1, Some(0x0101), false), "offered again");
        }
        let mut r = Rollout::new(0x0102);
        r.ended(0, port(1), Outcome::Confirmed);
        assert!(!r.failed(1) && !r.halted());
    }

    #[test]
    fn a_rollback_keeps_why_the_device_said_it_failed() {
        let mut r = Rollout::new(0x0102);
        r.started(port(1));
        r.ended(0, port(1), Outcome::RolledBack(UpdateError::TrialNotAnswered));
        let view = r.view(0, 1, Some(0x0101), false, None);
        assert_eq!((view.outcome, view.error), (RolloutOutcome::RolledBack, UpdateError::TrialNotAnswered));
    }

    #[test]
    fn every_port_keeps_why_its_own_device_failed_until_it_is_offered_the_image_again() {
        use heatbus_protocol::master::MasterError;
        let lost = Outcome::Failed(SendError::Unreachable(crate::poll::Failure::Timeout));
        let ends = [
            (Outcome::RolledBack(UpdateError::TrialReset), UpdateError::TrialReset, true),
            (Outcome::RolledBack(UpdateError::None), UpdateError::TrialLost, true),
            (Outcome::Failed(SendError::Unconfirmed), UpdateError::Silent, true),
            (Outcome::Failed(SendError::Refused(MasterError::Exception(3))), UpdateError::Refused, true),
            (Outcome::Failed(SendError::Failed(UpdateError::Hash)), UpdateError::Hash, true),
            (lost, UpdateError::CutOff, false),
            (Outcome::Failed(SendError::OnTrial), UpdateError::OnTrial, false),
        ];
        let mut r = Rollout::new(0x0102);
        for (p, (outcome, _, _)) in (1..).zip(ends) {
            r.started(port(p));
            r.ended(0, port(p), outcome);
        }
        let shown = |r: &Rollout, p| {
            let view = r.view(1_000, p, Some(0x0101), false, None);
            (view.port_error, view.failed)
        };
        for (p, (_, error, failed)) in (1..).zip(ends) {
            assert_eq!(shown(&r, p), (error, failed), "port {p}");
        }
        r.started(port(6));
        assert_eq!(shown(&r, 6), (UpdateError::None, false), "offered it again");
        r.retry(1);
        assert_eq!(shown(&r, 1), (UpdateError::None, false), "a retry forgets it");
    }

    #[test]
    fn a_transfer_cut_off_is_tried_again_later_without_a_halt() {
        let failure = crate::poll::Failure::Timeout;
        let cut_off = [SendError::Unreachable(failure), SendError::Busy];
        for outcome in cut_off.map(Outcome::Failed) {
            let mut r = Rollout::new(0x0102);
            r.started(port(1));
            r.ended(0, port(1), outcome);
            assert!(!r.halted() && !r.failed(1));
            assert!(!r.offer(RETRY_MS - 1, 1, Some(0x0101), false), "not before {RETRY_MS} ms");
            assert!(r.offer(RETRY_MS, 1, Some(0x0101), false));
            assert!(r.offer(SETTLE_MS, 2, Some(0x0101), false), "another port goes on");
        }
    }

    // Bench, 21.12.2026: a unit still trying 0.151 was offered 0.153, and was
    // left for ten minutes as one that had stopped answering.
    #[test]
    fn a_device_still_on_trial_is_offered_the_image_once_the_trial_is_over() {
        let mut r = Rollout::new(0x0102);
        r.started(port(1));
        r.ended(0, port(1), Outcome::Failed(SendError::OnTrial));
        assert!(!r.halted() && !r.failed(1));
        assert!(!r.offer(SETTLE_MS - 1, 1, Some(0x0101), false));
        assert!(r.offer(SETTLE_MS, 1, Some(0x0101), false));
    }

    // Bench, 21.12.2026: the root restarted into a new release, its counter
    // back at 0, and K2 sent its units the one that had failed again.
    #[test]
    fn a_parent_that_restarted_asks_for_no_retry() {
        let mut r = Rollout::new(0x0102);
        r.retry(2);
        r.started(port(1));
        r.ended(0, port(1), Outcome::RolledBack(UpdateError::TrialReset));
        r.retry(0);
        assert!(r.halted() && r.failed(1));
        r.retry(1);
        assert!(!r.halted() && !r.failed(1), "the first retry after it");
    }

    #[test]
    fn a_failure_below_a_child_halts_its_parent_too() {
        let mut r = Rollout::new(0x0102);
        r.halt();
        assert!(r.halted());
        assert!(!r.offer(0, 1, Some(0x0101), false));
        let held = Some(Sending { sent: 10, size: 10, held: true });
        assert_eq!(r.view(0, 1, Some(0x0101), false, held).state, RolloutState::Halted);
        r.retry(5);
        assert!(!r.halted());
    }

    #[test]
    fn after_an_offer_the_mirror_is_given_time_to_show_the_new_version() {
        // The bench (15.12.2026): a unit just confirmed still read the old
        // version in the mirror, and was offered the image again at once.
        for outcome in [Outcome::Confirmed, Outcome::Current] {
            let mut r = Rollout::new(0x0102);
            r.ended(0, port(1), outcome);
            assert!(!r.offer(SETTLE_MS - 1, 1, Some(0x0101), false));
            assert!(r.offer(SETTLE_MS, 1, Some(0x0101), false), "{outcome:?}");
        }
    }

    #[test]
    fn the_view_says_what_the_rollout_waits_for_and_a_pause_holds_it() {
        let mut r = Rollout::new(0x0102);
        let state = |r: &Rollout, now, running, paused| r.view(now, 1, running, paused, None).state;
        assert_eq!(state(&r, 0, Some(0x0101), false), RolloutState::Sending, "would send now");
        let held = Some(Sending { sent: 60_000, size: 60_000, held: true });
        let view = r.view(60_000, 1, Some(0x0101), false, held);
        assert_eq!(
            (view.state, view.version, view.progress_pct),
            (RolloutState::Holding, 0x0102, Some(100)),
            "sent, held until the go"
        );
        assert_eq!(r.view(60_000, 1, Some(0x0101), true, held).state, RolloutState::Paused);
        assert_eq!(state(&r, 0, Some(0x0101), true), RolloutState::Paused);
        assert!(!r.offer(0, 1, Some(0x0101), true), "paused: nothing starts");
        assert_eq!(state(&r, 0, Some(0x0102), false), RolloutState::Done, "the device runs it");
        assert_eq!(state(&r, 0, None, false), RolloutState::Settling, "not known yet: not done");
        assert_eq!(state(&r, 0, None, true), RolloutState::Paused);
        // Unknown for longer than a restart takes: gone, not waited for.
        r.aim(10_000, 1, 0x0102, None);
        r.aim(20_000, 1, 0x0102, None);
        assert_eq!(state(&r, 10_000 + UNKNOWN_MS - 1, None, false), RolloutState::Settling, "a restart");
        assert_eq!(state(&r, 10_000 + UNKNOWN_MS, None, false), RolloutState::Done, "gone");
        r.aim(10_000 + UNKNOWN_MS, 1, 0x0102, Some(0x0101));
        r.aim(10_000 + UNKNOWN_MS + 1, 1, 0x0102, None);
        assert_eq!(
            state(&r, 10_000 + UNKNOWN_MS + 1, None, false),
            RolloutState::Settling,
            "seen again: counted afresh"
        );

        let unit = Path::from_hops(&[1]).unwrap();
        r.started(unit);
        let view = r.view(0, 1, Some(0x0101), true, Some(Sending { sent: 30_000, size: 60_000, held: false }));
        assert_eq!((view.state, view.progress_pct, view.device), (RolloutState::Sending, Some(50), unit), "under way");
        r.ended(80_000, unit, Outcome::RolledBack(UpdateError::None));
        let view = r.view(80_000, 1, Some(0x0101), false, None);
        assert_eq!(
            (view.state, view.outcome, view.progress_pct),
            (RolloutState::Halted, RolloutOutcome::RolledBack, None)
        );
        r.retry(1);
        assert_eq!(state(&r, 110_000, Some(0x0102), false), RolloutState::Done);
        let mut r = Rollout::new(0x0102);
        r.ended(0, port(1), Outcome::Confirmed);
        assert_eq!(state(&r, 1, Some(0x0101), false), RolloutState::Settling);
    }
}
