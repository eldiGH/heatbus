// Times as the page shows them.

/** The root's clock now: its last time, moved on by what passed on the page's clock since it came. */
export function rootNow(clock: { utc: number | null; at: number } | null, now: number): number | null {
  if (!clock || clock.utc === null) return null;
  return clock.utc + Math.max(0, now - clock.at);
}

/** How far the root's clock is from this computer's, or `null` within `toleranceMs` (the feed's own delay). */
export function drift(clock: { utc: number | null; at: number } | null, toleranceMs = 2000): string | null {
  if (!clock || clock.utc === null) return null;
  const ms = clock.utc - clock.at;
  if (Math.abs(ms) < toleranceMs) return null;
  const way = ms > 0 ? 'ahead of' : 'behind';
  return `${span(Math.abs(ms))} ${way} this computer`;
}

const HOUR = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' });

/** The hour `at`, as this browser writes it: "23:41". */
export function clock(at: number): string {
  return HOUR.format(at);
}

/** A length of time, roughly: "4 s", "3 min", "2 h", "5 days". */
export function span(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  const min = Math.round(s / 60);
  if (min < 60) return `${min} min`;
  const h = Math.round(min / 60);
  if (h < 48) return `${h} h`;
  return `${Math.round(h / 24)} days`;
}

/** `s` whole seconds counted down: "45 s", "1:05". */
export function countdown(s: number): string {
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}
