// How fast an image comes to a device, and how long the rest of it still takes, from the figures the feed tells: the
// root's own in bytes, any other's in whole per cent of its image, as its coordinator tells no more.

/** Of how long the speed is, ms: what the line did before says little of what it does now. */
const WINDOW_MS = 10_000;
/** From how long on a speed is told: the first figures come unevenly. */
const ENOUGH_MS = 2_000;
/** After how long without a new figure nothing is told, at least: a grandchild's come every 10 s. */
const SILENT_MS = 15_000;

/** One figure: `done` had come at `at`, on the page's clock. */
interface Figure {
  at: number;
  done: number;
}

/** A transfer under way: its latest figures, oldest first, of `of` in all. */
export interface Transfer {
  figures: readonly Figure[];
  of: number;
}

/** `before` with a figure more: `done` of `of`, told at `at`. One that has less than before began again. */
export function told(before: Transfer | undefined, done: number, of: number, at: number): Transfer {
  const last = before?.figures.at(-1);
  if (!before || !last || before.of !== of || done < last.done) return { figures: [{ at, done }], of };
  // The feed tells the figure again for other reasons than that it moved.
  if (done === last.done) return before;
  const inside = before.figures.findIndex((figure) => at - figure.at <= WINDOW_MS);
  // The last one before the window still holds at its start.
  const from = inside === -1 ? before.figures.length - 1 : Math.max(inside - 1, 0);
  return { figures: [...before.figures.slice(from), { at, done }], of };
}

/** How much of `transfer` comes in a second, and in how many ms the rest will have come; `null` while not known. */
export function speed(transfer: Transfer, now: number): { perSecond: number; leftMs: number } | null {
  const [first, before, last] = [transfer.figures[0], transfer.figures.at(-2), transfer.figures.at(-1)];
  if (!first || !before || !last || last.at - first.at < ENOUGH_MS) return null;
  // On a slow line a per cent takes longer than that.
  if (now - last.at > Math.max(SILENT_MS, 2 * (last.at - before.at))) return null;
  const perMs = (last.done - first.done) / (last.at - first.at);
  return { perSecond: perMs * 1000, leftMs: Math.max(0, (transfer.of - last.done) / perMs - (now - last.at)) };
}

/** How long is left, in words, in steps that do not flicker. */
function leftWords(ms: number): string {
  const seconds = ms / 1000;
  if (seconds <= 5) return 'a few seconds left';
  if (seconds <= 55) return `about ${Math.ceil(seconds / 5) * 5} s left`;
  const minutes = Math.ceil(seconds / 60);
  return minutes < 90 ? `about ${minutes} min left` : `about ${Math.round(minutes / 60)} h left`;
}

/** `bytes` a second in words: `48 KB/s`, `0.8 KB/s`. */
function speedWords(bytes: number): string {
  const kilobytes = bytes / 1000;
  return `${kilobytes < 10 ? kilobytes.toFixed(1) : Math.round(kilobytes)} KB/s`;
}

/** `transfer`'s speed, where its figures are in `bytes`, and how long is left, in words; `null` while not known. */
export function paceWords(transfer: Transfer, bytes: boolean, now: number): string | null {
  const s = speed(transfer, now);
  if (!s) return null;
  return bytes ? `${speedWords(s.perSecond)}, ${leftWords(s.leftMs)}` : leftWords(s.leftMs);
}
