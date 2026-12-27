// What a room's control says of its temperatures (`views/Room.svelte`): the one under its large buttons, by what
// it is now, and under it, in lines of their own, what follows a hold and the room's normal temperature where the
// large one is not that. So the normal temperature needs no name: each line says what it does.

import type { Zone } from './messages.ts';
import { clockDay } from './time.ts';

/** A line under the large value. */
export type Under =
  /** The normal temperature, with buttons of its own, called by what it does now. */
  | { kind: 'normal'; label: string }
  /** What follows the hold, where that is the week's to say and not set here: `value` in °C, `null` where it is not known. */
  | { kind: 'then'; label: string; value: number | null };

/** The control's words. */
export interface Lines {
  /**
   * What the large value is: a `hold`'s temperature, the room's `normal` one, or what it heats to `now` by its
   * week, where a change is of the level in force, for good (§8.7). The value is drawn anew as this changes.
   */
  main: 'hold' | 'normal' | 'now';
  /** The words over the large value. */
  label: string;
  /** What is said under those words; `null` for nothing. */
  note: string | null;
  /** The lines under it, in their order. */
  under: readonly Under[];
}

/** The normal temperature's line where the week has other levels: its blank half hours are it (`lib/week.ts`). */
const BLANK: Under = { kind: 'normal', label: 'Normal' };

/**
 * A room's control in words, at `now`. By the hold and whether the week changes anything (`flat`) alone, not by
 * where the setpoint comes from (`source`), which the feed tells a message after the hold: the lines would change
 * twice. A room whose week is of Normal alone has one temperature: what it heats to is its normal temperature. A hold
 * that is `away`'s, the whole house's (`lib/absence.ts`), is called that.
 */
export function lines(zone: Pick<Zone, 'flat' | 'hold'>, now: number, away = false): Lines {
  const changes = !zone.flat;
  if (zone.hold) {
    return {
      main: 'hold',
      label: away ? 'Away at' : 'Hold at',
      // A hold may last days: its end is said with its day where that is not today.
      note: `until ${clockDay(zone.hold.until, now)}`,
      under: changes
        ? [{ kind: 'then', label: 'Then, by its week', value: zone.hold.then }, BLANK]
        : [{ kind: 'normal', label: 'Then back to' }],
    };
  }
  return changes
    ? { main: 'now', label: 'Heat to', note: null, under: [BLANK] }
    : { main: 'normal', label: 'Heat to', note: null, under: [] };
}

/** For how long after a change for good a hold still takes that change for its own, ms. */
export const TAKEN_MS = 60_000;

/**
 * What a room's normal temperature was before it was changed here a moment ago. One who sets 23° and then presses
 * "2 h" means 23° for two hours, not for good: a hold started within `TAKEN_MS` of such a change puts the normal
 * temperature back (`back`), once the root took it (`forget`).
 */
export class Before {
  private was: number | null = null;
  private at = 0;

  /** The normal temperature is being changed at `now`, and was `normal` until then. */
  changed(normal: number, now: number): void {
    if (this.was === null || now - this.at > TAKEN_MS) this.was = normal;
    this.at = now;
  }

  /**
   * A hold at `value` is asked for at `now`: the normal temperature to put back once it is taken, `null` where
   * there is none to. It is kept until `forget`, so a hold the root did not take can be asked again.
   */
  back(value: number, now: number): number | null {
    const was = this.was;
    return was !== null && now - this.at <= TAKEN_MS && was !== value ? was : null;
  }

  /** The hold was taken, or the room was changed by other means: nothing more is put back. */
  forget(): void {
    this.was = null;
  }
}
