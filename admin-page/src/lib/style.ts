// The page's stylesheet, made sure of before anything is shown: the root serves two connections, and a page loaded
// beside others' was refused it once and stood there as bare text (bench, 22.12.2026). The script runs only after
// the stylesheet came or failed, so it can tell.

/** How often a stylesheet that did not come is asked for again. */
export const STYLE_TRIES = 5;

/** What making sure of the stylesheet does in the world. */
export interface StyleEffects {
  /** Whether the stylesheet is there; `true` too where the page has none of its own. */
  there: () => boolean;
  /** Ask for it again; whether it came. */
  again: () => Promise<boolean>;
  /** Wait before the next try. */
  wait: () => Promise<void>;
}

/** Settles once the stylesheet is there, or was asked for `STYLE_TRIES` times: a bare page is better than none. */
export async function styled({ there, again, wait }: StyleEffects): Promise<void> {
  if (there()) return;
  for (let tries = 1; !(await again()) && tries < STYLE_TRIES; tries += 1) await wait();
}
