//! What changed in a room unit's mirror, for logs and for publishing
//! (§13.7): the registers that differ between two mirrors, and what each
//! good full read brought.

use heatbus_registers::{Access, Reg, room_unit as ru};

use super::{LEN, Request, RoomUnitPoller, index};

/// A register whose value differs between two mirrors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    /// The register.
    pub reg: &'static Reg,
    /// Its raw bits before; `None` when there was no mirror before.
    pub old: Option<u32>,
    /// Its raw bits now.
    pub new: u32,
}

/// Registers that change by themselves and do not move `change_counter`
/// (§5.4): uptime, the hold countdown, error ageing, the clock.
pub const TICKING: [&Reg; 5] =
    [&ru::UPTIME, &ru::OVERRIDE_REMAINING, &ru::LAST_ERROR_AGE, &ru::LOCAL_TIME, &ru::HOLD_REMAINING];

/// Whether `reg` is one of the [`TICKING`] registers.
pub fn is_ticking(reg: &Reg) -> bool {
    TICKING.iter().any(|t| t.addr == reg.addr)
}

/// The registers whose value differs between two mirrors, in address order;
/// every register when there was no mirror before. Two kinds are left out:
/// the hot block's copies, which repeat other registers, and write-only
/// registers such as `cmd`, which read 0 whatever was written.
pub fn between<'a>(before: Option<&'a [u16; LEN]>, after: &'a [u16; LEN]) -> impl Iterator<Item = Change> + 'a {
    diff(before, after)
}

/// [`between`], for a `before` that is borrowed or owned.
fn diff<'a, B: AsRef<[u16]> + 'a>(before: Option<B>, after: &'a [u16; LEN]) -> impl Iterator<Item = Change> + 'a {
    ru::BLOCK.registers.iter().filter(|r| r.alias_of.is_none() && r.access != Access::Write).filter_map(move |reg| {
        let at = index(reg.addr);
        let new = reg.bits_from_words(&after[at..])?;
        let old = before.as_ref().and_then(|b| reg.bits_from_words(&b.as_ref()[at..]));
        (old != Some(new)).then_some(Change { reg, old, new })
    })
}

/// What each good full read changed, for a log (§5.4: the full read is
/// where everything outside the hot block arrives). The first read lists
/// every register [`between`] shows; later ones leave out the [`TICKING`]
/// registers, which change on every read. Once the poller drops its mirror
/// (removed, or incompatible), the next full read is listed whole again.
#[derive(Clone, Debug, Default)]
pub struct FullReadLog {
    last: Option<[u16; LEN]>,
}

impl FullReadLog {
    /// Nothing read yet.
    pub const fn new() -> FullReadLog {
        FullReadLog { last: None }
    }

    /// Call after every reply: the changes `request` brought, if it was a
    /// good full read; nothing otherwise.
    pub fn update<'a>(&mut self, poller: &'a RoomUnitPoller, request: Request) -> impl Iterator<Item = Change> + 'a {
        let fresh = match poller.mirror() {
            None => {
                self.last = None;
                None
            }
            Some(mirror) if request == Request::Full && poller.last_problem().is_none() => {
                Some((self.last.replace(*mirror), mirror))
            }
            Some(_) => None,
        };
        fresh.into_iter().flat_map(|(before, after)| {
            let first = before.is_none();
            diff(before, after).filter(move |c| first || !is_ticking(c.reg))
        })
    }
}
