//! Minimum open pipe length (§10.6): a coordinator keeps at least `L_min`
//! of loop open on its manifold. When regulation would close more,
//! zones are held open in a fixed priority order (the least harmful first).

/// Most zones one call handles (the forced mask is a `u32`).
pub const MAX_ZONES: usize = 32;

/// Force zones open, in `priority` order, until the open pipe length reaches
/// `l_min`. `open[i]` and `lengths[i]` describe zone `i`, in any one unit of
/// length, `l_min` in the same (a coordinator's are 0.1 m). Returns a mask
/// of the zones that were forced open (bit i = zone i). If every zone is
/// open and the length is still short, nothing more can be done.
///
/// The slices come from configuration, so they need not agree: a zone
/// without a length, or past [`MAX_ZONES`], is never forced, and a priority
/// naming a zone that does not exist is skipped.
pub fn enforce(open: &mut [bool], lengths: &[u16], priority: &[usize], l_min: u32) -> u32 {
    let mut total: u32 = open.iter().zip(lengths).filter(|(o, _)| **o).map(|(_, l)| u32::from(*l)).sum();
    let mut forced = 0u32;
    for &zone in priority.iter().filter(|&&zone| zone < MAX_ZONES) {
        if total >= l_min {
            break;
        }
        if let (Some(o), Some(&length)) = (open.get_mut(zone), lengths.get(zone))
            && !*o
        {
            *o = true;
            total += u32::from(length);
            forced |= 1 << zone;
        }
    }
    forced
}

#[cfg(test)]
mod tests {
    use super::*;

    // Zone 0 is the large open space (four loops), first in priority.
    const LENGTHS: [u16; 4] = [284, 60, 70, 55];
    const PRIORITY: [usize; 4] = [0, 2, 1, 3];

    #[test]
    fn nothing_forced_when_enough_is_open() {
        let mut open = [true, false, false, false];
        assert_eq!(enforce(&mut open, &LENGTHS, &PRIORITY, 200), 0);
        assert_eq!(open, [true, false, false, false]);
    }

    #[test]
    fn forces_in_priority_order_until_satisfied() {
        let mut open = [false, false, false, true];
        let forced = enforce(&mut open, &LENGTHS, &PRIORITY, 300);
        assert_eq!(forced, 0b0001);
        assert_eq!(open, [true, false, false, true]);

        let mut open = [false; 4];
        let forced = enforce(&mut open, &LENGTHS, &PRIORITY, 340);
        assert_eq!(forced, 0b0101, "284 is short, 284 + 70 is enough");
    }

    #[test]
    fn a_configuration_that_does_not_fit_is_not_a_panic() {
        // Lengths for fewer zones than there are, a priority naming a zone
        // that does not exist: those zones are never forced.
        let mut open = [false; 4];
        assert_eq!(enforce(&mut open, &LENGTHS[..2], &[7, 1, 3, 0], 10_000), 0b0011);
        assert_eq!(open, [true, true, false, false]);
        // More zones than the mask holds: the ones past it are never forced.
        let mut open = [false; MAX_ZONES + 1];
        let lengths = [10; MAX_ZONES + 1];
        let forced = enforce(&mut open, &lengths, &[MAX_ZONES, 0], 10_000);
        assert_eq!(forced, 0b1);
        assert!(!open[MAX_ZONES]);
    }

    #[test]
    fn opens_everything_if_the_target_is_unreachable() {
        let mut open = [false; 4];
        assert_eq!(enforce(&mut open, &LENGTHS, &PRIORITY, 10_000), 0b1111);
    }
}
