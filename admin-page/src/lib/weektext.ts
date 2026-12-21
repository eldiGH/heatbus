// A zone's week as text, as a backup file has it (the tools' `week.rs`): a line for each day or group of days, each a
// range of half hours and a temperature. Every half hour that no range covers is the zone's normal temperature, a
// range may run past midnight into the next day, and a later one wins.
//
//     mon-fri 06:30-08:00 21.0  22:00-06:30 18.0
//     sat,sun 08:00-24:00 21.5   # comments are skipped

import { Fault } from './values.ts';
import { CELLS, DAYS, DAY_CELLS, type Cell, type Week, clockOf, periods } from './week.ts';

/** The days' names, Monday first. */
const NAMES = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'];

/** `week` as text: a line a day that has anything. */
export function showWeek(week: Week): string {
  return Array.from({ length: DAYS }, (_, day) => {
    const ranges = periods(week, day).map((p) => `${clockOf(p.from)}-${clockOf(p.to)} ${p.value.toFixed(1)}`);
    return ranges.length === 0 ? '' : `${NAMES[day] ?? ''} ${ranges.join('  ')}\n`;
  }).join('');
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

/** The week in `text`, of `what`; a `Fault` where it is none. */
export function readWeek(what: string, text: string): Week {
  const week: Cell[] = Array.from({ length: CELLS }, () => null);
  for (const whole of text.split('\n')) {
    const line = (whole.split('#')[0] ?? '').trim();
    if (line === '') continue;
    const wrong = (why: string) => new Fault(`${what}: the week’s line “${line}”: ${why}.`);
    const [spec = '', ...words] = line.split(/\s+/);
    const on = days(spec);
    if (on === null) throw wrong('it starts with a day, as mon, mon-fri or sat,sun');
    if (words.length === 0 || words.length % 2 !== 0) throw wrong('a time range and a temperature, in pairs');
    for (let i = 0; i < words.length; i += 2) {
      const [range = '', value = ''] = words.slice(i, i + 2);
      const ends = range.split('-').map(halfHour);
      const [from = null, to = null] = ends;
      if (ends.length !== 2 || from === null || to === null) throw wrong(`${range} is no range like 06:30-08:00`);
      const celsius = /^\d+(\.\d)?$/.test(value) ? Number(value) : 0;
      if (celsius < 5 || celsius > 30) throw wrong(`${value} is no temperature from 5.0 to 30.0`);
      const length = to > from ? to - from : to + DAY_CELLS - from;
      for (const day of on) {
        for (let cell = 0; cell < length; cell += 1) week[(day * DAY_CELLS + from + cell) % CELLS] = celsius;
      }
    }
  }
  return week;
}
