// What a coordinator's actuator channels do, in words (docs/notes/admin-page.md, "The structure"): each one's
// zone, whether its loop is open and why, and whether its actuators are powered. The why is the zone's own state, as
// the feed tells it: the channel only follows.

import { degrees, dutyWords, failsafeWords, onDuty, percent, switchWords, whenWords } from './format.ts';
import type { Channel, Zone } from './messages.ts';
import { countdown } from './time.ts';

/** A channel's state at a glance: its loop open, held open or closed, or the channel in no zone. */
export type Flow = 'open' | 'kept' | 'closed' | 'unused';

/** What a channel does, in words. */
export interface ChannelWords {
  flow: Flow;
  /** Its valve, as it is told to be, since nothing measures it: "Valve open", "Valve about to open in 25 s" while it waits for
   * power, "Not in use". */
  valve: string;
  /** Why, from its zone's state; `null` where there is nothing to say. */
  why: string | null;
  /** Its actuators' type. */
  type: string;
  /** Whether they are powered. */
  power: string;
}

/** Why a zone's loop is open or closed, from its regulation, and until when where time alone switches it. */
function reason(zone: Zone | undefined, open: boolean, now: number | null): string | null {
  // A zone the feed tells nothing of has no unit and no name.
  if (!zone || zone.regulation === null) return open ? 'Nothing regulates its room: open, as a failsafe' : null;
  switch (zone.regulation) {
    case 'lost':
    case 'holding':
      return [failsafeWords(zone), switchWords(zone, now)].filter((words) => words !== null).join('. ');
    case 'boot':
      // One closed all the same is driven from another board, which has not heard of the zone's start yet.
      return open ? failsafeWords(zone) : null;
    case 'ok':
      break;
  }
  if (onDuty(zone))
    return `Its room has no unit: open ${percent(zone.share)} of the time. ${dutyWords(zone, now) ?? ''}`;
  if (zone.target === null) return null;
  // The guard's floor lies above what the room is set to.
  const guard = zone.setpoint !== null && zone.target > zone.setpoint ? ', the condensation guard’s floor' : '';
  if (open) return switchWords(zone, now) ?? `Its room heats to ${degrees(zone.target)}${guard}`;
  return `Its room is warm enough: ${degrees(zone.current)}, to ${degrees(zone.target)}${guard}`;
}

/** What a valve that waits for power is about to do, and in how long where that is known. */
function aboutTo(move: 'open' | 'close', turn: number | null, now: number | null): string {
  const left = turn === null || now === null ? 0 : Math.ceil((turn - now) / 1000);
  return `Valve about to ${move}${left > 0 ? ` in ${countdown(left)}` : ''}`;
}

const POWER = { on: 'powered', off: 'no power', waiting: 'waiting for power' } as const;

/** Who opened or closed it, and until when: "By hand until 14:30, in 12 min", "With its whole room, by hand". */
export function byHandWords({ until, room }: NonNullable<Channel['test']>, now: number | null): string {
  const when = until === null ? '' : ` until ${whenWords(until, now)}`;
  return `${room ? 'With its whole room, by hand' : 'By hand'}${when}`;
}

/** What a channel opened or closed by hand does, whatever its zone needs. */
function testedWords(
  channel: Channel,
  test: NonNullable<Channel['test']>,
  type: string,
  now: number | null,
): ChannelWords {
  const open = channel.valve !== 'closed';
  const move = open ? 'open' : 'close';
  return {
    flow: open ? 'open' : 'closed',
    valve: channel.feed === 'waiting' ? aboutTo(move, channel.turn, now) : `Valve ${open ? 'open' : 'closed'}`,
    why: byHandWords(test, now),
    type,
    power: POWER[channel.feed],
  };
}

/** What `channel` does, with its zone as the feed tells it (`undefined` where it tells none), at `now` by the root's
 * clock (`null` while that is not known, or the channel is only as it was last told). */
export function channelWords(channel: Channel, zone: Zone | undefined, now: number | null): ChannelWords {
  const type = channel.nc ? 'Normally closed' : 'Normally open';
  if (channel.test) return testedWords(channel, channel.test, type, now);
  if (channel.zone === null) return { flow: 'unused', valve: 'Not in use', why: null, type, power: 'no power' };
  const power = POWER[channel.feed];
  // Power opens a normally closed actuator and closes a normally open one: until it comes, the valve is as it was.
  const waits = channel.feed === 'waiting';
  switch (channel.valve) {
    case 'kept_open':
      return {
        flow: 'kept',
        valve: waits ? aboutTo('open', channel.turn, now) : 'Valve held open',
        why: 'The minimum open pipe length holds it open',
        type,
        power,
      };
    case 'open':
      return {
        flow: 'open',
        valve: waits ? aboutTo('open', channel.turn, now) : 'Valve open',
        why: reason(zone, true, now),
        type,
        power,
      };
    case 'closed':
      return {
        flow: 'closed',
        valve: waits ? aboutTo('close', channel.turn, now) : 'Valve closed',
        why: reason(zone, false, now),
        type,
        power,
      };
  }
}

/** Why channels wait for power, said once for all that do (§10.4: an actuator's inrush lasts up to two minutes); `null`
 * with none waiting. */
export function waitingWords(channels: readonly Channel[]): string | null {
  const count = channels.filter((channel) => channel.feed === 'waiting').length;
  if (count === 0) return null;
  return `${count} waiting for power: channels start one at a time, 30 s apart`;
}

/** How many of a board's channels in use are open, in words; `null` with none in use. */
export function openWords(channels: readonly Channel[]): string | null {
  const used = channels.filter((channel) => channel.zone !== null);
  if (used.length === 0) return null;
  const open = used.filter((channel) => channel.valve !== 'closed').length;
  return `${open} of ${used.length} open`;
}
