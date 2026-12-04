//! Minimum open pipe length (§10.6): a coordinator keeps at least `L_min`
//! metres of loop open on its manifold. When regulation would close more,
//! zones are held open in a fixed priority order (the least harmful first).

/// Most zones one call handles (the forced mask is a `u32`).
pub const MAX_ZONES: usize = 32;

/// Force zones open, in `priority` order, until the open pipe length reaches
/// `l_min_m`. `open[i]` and `lengths_m[i]` describe zone `i`. Returns a mask
/// of the zones that were forced open (bit i = zone i). If every zone is
/// open and the length is still short, nothing more can be done.
pub fn enforce(open: &mut [bool], lengths_m: &[u16], priority: &[usize], l_min_m: u32) -> u32 {
    assert!(open.len() <= MAX_ZONES && lengths_m.len() == open.len());
    let mut total: u32 = open.iter().zip(lengths_m).filter(|(o, _)| **o).map(|(_, l)| u32::from(*l)).sum();
    let mut forced = 0u32;
    for &zone in priority {
        if total >= l_min_m {
            break;
        }
        if let Some(o) = open.get_mut(zone)
            && !*o
        {
            *o = true;
            total += u32::from(lengths_m[zone]);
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
    fn opens_everything_if_the_target_is_unreachable() {
        let mut open = [false; 4];
        assert_eq!(enforce(&mut open, &LENGTHS, &PRIORITY, 10_000), 0b1111);
    }
}
