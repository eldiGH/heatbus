// A zone's levels and its week as text, as a backup file has them (the tools' `week.rs`): a line for each level beside
// Normal, then a line for each day or group of days, each a range of half hours and the level that applies in it.
// Every half hour that no range covers is Normal's, a range may run past midnight into the next day, and a later one
// wins. A range may name a temperature, written with its decimal, as a week was written before levels: it takes the
// level of that temperature, or the first not in use. A level has one temperature: a second line for it with another
// is refused.
//
//     level 1 21.0
//     level 2 18.0
//     mon-fri 06:30-08:00 1  22:00-06:30 2
//     sat,sun 08:00-24:00 1   # comments are skipped

import { Fault } from './values.ts';
import {
  BLANK,
  CELLS,
  DAYS,
  DAY_CELLS,
  LEVELS,
  NORMAL,
  type Shape,
  type Week,
  clockOf,
  levelsInUse,
  periods,
} from './week.ts';

/** The days' names, Monday first. */
const NAMES = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'];

/** `week` as text: a line a level in use, then a line a day that has anything. */
export function showWeek(week: Week): string {
  const levels = levelsInUse(week).map((level) => `level ${level} ${(week.levels[level - 1] ?? 0).toFixed(1)}\n`);
  return levels.join('') + showShape(week);
}

/** Which level applies when in `week`, as text, a line a day that has anything: a week that rooms share. */
export function showShape(week: Shape): string {
  const days = Array.from({ length: DAYS }, (_, day) => {
    const ranges = periods(week, day).map((p) => `${clockOf(p.from)}-${clockOf(p.to)} ${p.level}`);
    return ranges.length === 0 ? '' : `${NAMES[day] ?? ''} ${ranges.join('  ')}\n`;
  });
  return days.join('');
}

/** The days of `mon-fri`, `sat,sun`, `wed` or `all`, Monday as 0; `null` where it is none. */
function days(spec: string): number[] | null {
  if (spec === 'all') return NAMES.map((_, day) => day);
  const found: number[] = [];
  for (const part of spec.split(',')) {
    const ends = part.split('-').map((name) => NAMES.indexOf(name));
    const [from = -1, to = from] = ends;
    if (ends.length > 2 || from < 0 || to < from) return null;
    for (let day = from; day <= to; day += 1) found.push(day);
  }
  return found;
}

/** The half hour of its day that `06:30` starts, 48 for `24:00`; `null` where it is none. */
function halfHour(time: string): number | null {
  const [, h, m] = /^(\d{1,2}):(00|30)$/.exec(time) ?? [];
  const cell = h === undefined ? DAY_CELLS + 1 : Number(h) * 2 + (m === '30' ? 1 : 0);
  return cell <= DAY_CELLS ? cell : null;
}

/** The temperature of `21.5`, °C; `null` where it is none from 5.0 to 30.0. */
function temperature(value: string): number | null {
  const celsius = /^\d+(\.\d)?$/.test(value) ? Number(value) : 0;
  return celsius < 5 || celsius > 30 ? null : celsius;
}

/** The week in `text`, of `what`; a `Fault` where it is none. */
export function readWeek(what: string, text: string): Week {
  const week = readLines(what, text);
  const bare = week.cells.find((level) => level !== NORMAL && (week.levels[level - 1] ?? null) === null);
  if (bare === undefined) return week;
  throw new Fault(`${what}: the week’s level ${bare} has no temperature: add “level ${bare} …”.`);
}

/** The week that rooms share in `text`, of `what`: levels alone, a temperature being each room's; a `Fault` where it is
 * none. */
export function readShape(what: string, text: string): Shape {
  const { cells, levels } = readLines(what, text);
  if (levels.some((value) => value !== null)) {
    throw new Fault(`${what}: a week that rooms share names levels alone: the temperatures are each room’s.`);
  }
  return { cells };
}

/** What the lines of `text` say, whether each level they name has a temperature or not. */
function readLines(what: string, text: string): Week {
  const cells = [...BLANK.cells];
  const levels = [...BLANK.levels];
  for (const whole of text.split('\n')) {
    const line = (whole.split('#')[0] ?? '').trim();
    if (line === '') continue;
    const wrong = (why: string) => new Fault(`${what}: the week’s line “${line}”: ${why}.`);
    const [spec = '', ...words] = line.split(/\s+/);
    if (spec === 'level') {
      const [number = '', value = ''] = words;
      const level = /^[1-7]$/.test(number) ? Number(number) : null;
      const celsius = temperature(value);
      if (words.length !== 2 || level === null)
        throw wrong(`a level is “level N TEMPERATURE”, N from 1 to ${LEVELS - 1}`);
      if (celsius === null) throw wrong(`${value} is no temperature from 5.0 to 30.0`);
      const has = levels[level - 1] ?? null;
      if (has !== null && has !== celsius) throw wrong(`level ${level} already has another temperature`);
      levels[level - 1] = celsius;
      continue;
    }
    const on = days(spec);
    if (on === null) throw wrong('it starts with a day, as mon, mon-fri or sat,sun');
    if (words.length === 0 || words.length % 2 !== 0) throw wrong('a time range and a level, in pairs');
    for (let i = 0; i < words.length; i += 2) {
      const [range = '', named = ''] = words.slice(i, i + 2);
      const ends = range.split('-').map(halfHour);
      const [from = null, to = null] = ends;
      if (ends.length !== 2 || from === null || to === null) throw wrong(`${range} is no range like 06:30-08:00`);
      let level: number;
      if (named.includes('.')) {
        const celsius = temperature(named);
        if (celsius === null) throw wrong(`${named} is no temperature from 5.0 to 30.0`);
        const slot = levels.includes(celsius) ? levels.indexOf(celsius) : levels.indexOf(null);
        if (slot < 0) throw wrong(`more temperatures than the ${LEVELS - 1} levels`);
        levels[slot] = celsius;
        level = slot + 1;
      } else if (/^[0-7]$/.test(named)) level = Number(named);
      else throw wrong(`${named} is no level from 0 to ${LEVELS - 1}, nor a temperature as 21.0`);
      const length = to > from ? to - from : to + DAY_CELLS - from;
      for (const day of on) {
        for (let cell = 0; cell < length; cell += 1) cells[(day * DAY_CELLS + from + cell) % CELLS] = level;
      }
    }
  }
  return { cells, levels };
}
