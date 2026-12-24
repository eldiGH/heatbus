// A duty cycle as the page draws it (docs/notes/admin-page.md, "A room on a duty cycle, as built"): how long of each
// cycle a room's loops are open, where in it they are now, and the hour they open or close next.

import type { Zone } from './messages.ts';

/** The cycle, and the least its loops are open or closed in it, min: a copy of `heatbus_node::regulate::DUTY_CYCLE`. */
export const CYCLE_MIN = 120;
const LEAST_MIN = 6;

const MINUTE = 60_000;

/** How long of a cycle the loops are open at a share of `share` %, min, as `heatbus_control::tpi::on_time_s` has it. */
export function openMinutesOf(share: number): number {
  if (share <= 0) return 0;
  const on = Math.max((CYCLE_MIN * Math.min(share, 100)) / 100, LEAST_MIN);
  return CYCLE_MIN - on < LEAST_MIN ? CYCLE_MIN : on;
}

/**
 * When the loops of `zone`, told at `at`, open or close next, on the same clock; `null` where they stay as they are.
 * The root tells whole minutes begun, so the first telling is up to a minute late, and each next one, `before` being
 * what `told` came to, puts it right.
 */
export function nextTurn(
  zone: Zone,
  at: number,
  told: Zone | undefined,
  before: number | null | undefined,
): number | null {
  if (zone.switchMinutes === 0) return null;
  const latest = at + zone.switchMinutes * MINUTE;
  if (told?.open !== zone.open || told.share !== zone.share || typeof before !== 'number') return latest;
  // One too early for the minutes told is of a cycle the page did not see end.
  return before <= latest - MINUTE ? latest : Math.min(latest, before);
}

/** A cycle's dial, each a part of the whole round, 0 to 1, from its top. */
export interface Dial {
  /** Up to where the loops are open. */
  open: number;
  /** Where in the cycle it is now; `null` where the loops never switch, or that is not known. */
  at: number | null;
}

/** The dial of `zone`, whose loops switch at `turn` (`nextTurn`), at `now`. */
export function dial(zone: Zone, turn: number | null, now: number): Dial {
  const on = openMinutesOf(zone.share);
  const open = on / CYCLE_MIN;
  if (turn === null) return { open, at: null };
  const left = Math.max(0, turn - now) / MINUTE;
  const [from, to] = zone.open ? [0, on] : [on, CYCLE_MIN];
  return { open, at: Math.max(from, to - left) / CYCLE_MIN };
}

/** How long until `turn`, in words: minutes, and seconds in the last one. */
export function leftWords(turn: number, now: number): string {
  const s = Math.ceil((turn - now) / 1000);
  if (s <= 0) return 'any moment now';
  if (s < 60) return `in ${s} s`;
  const min = Math.ceil(s / 60);
  if (min < 60) return `in ${min} min`;
  return min % 60 === 0 ? `in ${min / 60} h` : `in ${Math.floor(min / 60)} h ${min % 60} min`;
}

/** How long of every cycle the loops of a room at `share` % are open, in words. */
export function openWords(share: number): string {
  const on = openMinutesOf(share);
  const hours = CYCLE_MIN / 60;
  if (on === 0) return 'Never open';
  if (on === CYCLE_MIN) return 'Open all the time';
  const [h, min] = [Math.floor(on / 60), Math.round(on % 60)];
  const parts = [h > 0 ? `${h} h` : '', min > 0 ? `${min} min` : ''].filter((part) => part !== '');
  return `Open ${parts.join(' ')} of every ${hours} h`;
}
