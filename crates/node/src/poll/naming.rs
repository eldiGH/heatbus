//! What a parent has still to write of the coordinators' names to one
//! child ([`crate::names`], §5.7; a proposal, 24.12.2026), for
//! [`ChildPoller`](super::child::ChildPoller).
//!
//! A name is its place's, so what a child holds is replaced, not added to:
//! after the child restarts, is identified again or is forgotten, the
//! parent writes `begin` to `board_names_sync`, the child's own name (empty
//! where its place has none), every name below it, and `end`, on which the
//! child forgets what was not written. A board moved here therefore keeps
//! no name it brought along. After that a changed name is written alone,
//! and the whole round again, every name with it, once a name's place is
//! given up, which only a round takes away below.
//!
//! The contract: [`Naming::due`] gives the next write with what it carries,
//! taken when the step is chosen, and the caller passes both back to
//! [`Naming::taken`] or [`Naming::refused`] with the child's answer, so a
//! change of the names in between is seen.

use core::fmt;

use heatbus_protocol::path::Path;

use crate::name::Name;
use crate::names::{BOARDS, Below};

/// One write of the names to a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum NameStep {
    /// `begin` to `board_names_sync`.
    Begin,
    /// The child's own name.
    Own,
    /// The name kept in place `i`, of a coordinator below the child.
    Below(u8),
    /// `end` to `board_names_sync`.
    End,
}

impl fmt::Display for NameStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NameStep::Begin => f.write_str("names: begin"),
            NameStep::Own => f.write_str("its name"),
            NameStep::Below(i) => write!(f, "name {i}"),
            NameStep::End => f.write_str("names: end"),
        }
    }
}

/// A coordinator and its name, as one write carries them: the path from
/// the child.
pub type Named = (Path, Name);

/// How far a round of all the names is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
enum Round {
    /// `begin` is still to write.
    Begin,
    /// `begin` was taken: the names, then `end`.
    Names,
    /// `end` was taken: a name that changes is written alone.
    Ended,
    /// The child takes no names: a build without them. Until it restarts.
    Off,
}

/// The names to keep on one child, and how far they are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Naming {
    /// What the child is to hold, each by its path from the child; its own
    /// under [`Path::HERE`].
    names: Below,
    round: Round,
    /// The child has its own name.
    own_held: bool,
    /// The places below whose names the child has, and those it refused.
    held: u16,
    refused: u16,
}

impl Naming {
    /// No names, and a round to write.
    pub const NEW: Naming = Naming { names: Below::NONE, round: Round::Begin, own_held: false, held: 0, refused: 0 };

    /// The child may hold anything by now: a round again, and what it
    /// refused it may take.
    pub const fn restart(&mut self) {
        *self = Naming { names: self.names, ..Naming::NEW };
    }

    /// The child's own name; empty where its place has none.
    fn own(&self) -> Name {
        self.names.iter().find(|(_, path, _)| path.is_here()).map_or(Name::EMPTY, |(_, _, name)| name)
    }

    /// Keep `names` on the child.
    pub fn want(&mut self, names: &Below) {
        let own = self.own();
        let mut given_up = false;
        for i in 0..BOARDS {
            let (old, new) = (self.names.get(i), names.get(i));
            if old != new {
                (self.held, self.refused) = (self.held & !(1 << i), self.refused & !(1 << i));
                // Its coordinator's name stays below until a round ends.
                given_up |= old.is_some_and(|(path, _)| !path.is_here() && new.is_none_or(|(to, _)| to != path));
            }
        }
        self.names = *names;
        if given_up && self.round != Round::Off {
            self.round = Round::Begin;
        }
        if self.own() != own {
            self.own_held = false;
        }
    }

    /// The next write, with the name it carries.
    pub fn due(&self) -> Option<(NameStep, Option<Named>)> {
        match self.round {
            Round::Off => return None,
            Round::Begin => return Some((NameStep::Begin, None)),
            Round::Names | Round::Ended => {}
        }
        if !self.own_held {
            return Some((NameStep::Own, Some((Path::HERE, self.own()))));
        }
        let settled = self.held | self.refused;
        let below = self.names.iter().find(|&(i, path, _)| !path.is_here() && settled & 1 << i == 0);
        if let Some((i, path, name)) = below {
            let place = u8::try_from(i).expect("16 places");
            return Some((NameStep::Below(place), Some((path, name))));
        }
        (self.round == Round::Names).then_some((NameStep::End, None))
    }

    /// The child took `step`, which carried `sent`.
    pub fn taken(&mut self, step: NameStep, sent: Option<Named>) {
        match step {
            // At its `end` the child forgets what is not written from here.
            NameStep::Begin => (self.round, self.held, self.refused) = (Round::Names, 0, 0),
            NameStep::Own => self.own_held |= sent == Some((Path::HERE, self.own())),
            // Unless another took its place meanwhile.
            NameStep::Below(i) => self.held |= u16::from(sent == self.names.get(usize::from(i))) << i,
            // Unless a round began again meanwhile.
            NameStep::End => {
                if self.round == Round::Names {
                    self.round = Round::Ended;
                }
            }
        }
    }

    /// The child refused `step`, which carried `sent`: a name below for
    /// which it has no room or which it cannot have there is left out; a
    /// child that refuses anything else takes no names.
    pub fn refused(&mut self, step: NameStep, sent: Option<Named>) {
        match step {
            NameStep::Below(i) => self.refused |= u16::from(sent == self.names.get(usize::from(i))) << i,
            NameStep::Begin | NameStep::Own | NameStep::End => self.round = Round::Off,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(entries: &[(&[u8], &str)]) -> Below {
        let mut names = crate::names::Names::DEFAULT;
        for (hops, name) in entries {
            // Through port 1, as the parent keeps them.
            let path = Path::from_hops(hops).unwrap().prepend(1).unwrap();
            names.set(path, Name::of(name).unwrap()).unwrap();
        }
        names.below.through(1)
    }

    /// Every write due, each taken by the child: the steps, a name's with
    /// the path and the name it carried.
    fn round(naming: &mut Naming) -> Vec<String> {
        let mut out = vec![];
        while let Some((step, sent)) = naming.due() {
            naming.taken(step, sent);
            out.push(match sent {
                Some((path, name)) => format!("{step}, {path}: {}", name.as_str()),
                None => step.to_string(),
            });
            assert!(out.len() < 40, "it ends");
        }
        out
    }

    #[test]
    fn a_child_is_told_all_its_names_between_begin_and_end_even_none() {
        let mut naming = Naming::NEW;
        let empty = ["names: begin", "its name, []: ", "names: end"];
        assert_eq!(round(&mut naming), empty, "a board moved here loses the name it brought");
        assert_eq!(naming.due(), None);
        naming.want(&names(&[(&[], "Attic"), (&[2], "Loft")]));
        assert_eq!(round(&mut naming), ["its name, []: Attic", "name 1, [2]: Loft"], "a name set later goes alone");
        naming.restart();
        assert_eq!(
            round(&mut naming),
            ["names: begin", "its name, []: Attic", "name 1, [2]: Loft", "names: end"],
            "after the child restarted, all again"
        );
    }

    #[test]
    fn a_place_given_up_is_taken_away_below_by_a_round() {
        let mut naming = Naming::NEW;
        naming.want(&names(&[(&[2], "Loft"), (&[3], "Shed")]));
        round(&mut naming);
        naming.want(&names(&[(&[3], "Shed")]));
        assert_eq!(round(&mut naming), ["names: begin", "name 0, [3]: Shed", "names: end"], "its own name it has");
    }

    /// The second review of 24.12.2026: the round wrote `begin` and `end`
    /// without the names the child held already, so it forgot them all.
    #[test]
    fn a_round_writes_again_the_names_that_keep_their_places() {
        let mut naming = Naming::NEW;
        naming.want(&names(&[(&[], "Attic"), (&[2], "Loft"), (&[3], "Shed")]));
        round(&mut naming);
        naming.want(&names(&[(&[], "Attic"), (&[2], "Loft")]));
        assert_eq!(round(&mut naming), ["names: begin", "name 1, [2]: Loft", "names: end"]);
    }

    #[test]
    fn a_write_overtaken_by_a_change_settles_nothing() {
        let mut naming = Naming::NEW;
        naming.want(&names(&[(&[2], "Loft")]));
        naming.taken(NameStep::Begin, None);
        naming.taken(NameStep::Own, Some((Path::HERE, Name::EMPTY)));
        let (step, sent) = naming.due().unwrap();
        assert_eq!(step, NameStep::Below(0));
        naming.want(&names(&[(&[2], "Attic")]));
        naming.taken(step, sent);
        assert_eq!(round(&mut naming), ["name 0, [2]: Attic", "names: end"]);
        // An `end` on its way while a place is given up ends nothing.
        naming.want(&names(&[(&[2], "Attic"), (&[3], "Shed")]));
        round(&mut naming);
        naming.want(&names(&[(&[2], "Attic")]));
        naming.taken(NameStep::End, None);
        assert_eq!(naming.due(), Some((NameStep::Begin, None)));
    }

    #[test]
    fn a_name_refused_is_left_out_and_a_child_without_names_left_alone() {
        let mut naming = Naming::NEW;
        naming.want(&names(&[(&[2], "Loft"), (&[3], "Shed")]));
        naming.taken(NameStep::Begin, None);
        naming.taken(NameStep::Own, Some((Path::HERE, Name::EMPTY)));
        let (step, sent) = naming.due().unwrap();
        naming.refused(step, sent);
        assert_eq!(round(&mut naming), ["name 1, [3]: Shed", "names: end"]);
        naming.restart();
        naming.refused(NameStep::Begin, None);
        assert_eq!(naming.due(), None, "a build without names");
        naming.restart();
        assert_eq!(naming.due(), Some((NameStep::Begin, None)), "until it restarts");
    }
}
