// The page following something that grows past the window's end, so that what opened is seen whole without a scroll
// of one's own. The window's end is where one can see to: on a phone the sections' bar lies over the page's last
// part (`Shell.svelte` marks it `data-covers`), and a keyboard takes what is under it.

/** How far from the window's end the followed thing's own end is kept, px. */
const CLEAR_PX = 20;

/** Where the page stops being seen, px from the window's top. */
function end(): number {
  const seen = window.visualViewport;
  const bottom = seen ? seen.offsetTop + seen.height : window.innerHeight;
  const bars = [...document.querySelectorAll('[data-covers]')].map((bar) => bar.getBoundingClientRect());
  // A bar that is not shown has no height.
  return Math.min(bottom, ...bars.filter((bar) => bar.height > 0).map((bar) => bar.top));
}

/** Scrolls so that `of`'s end is seen, where it is not. */
export function reveal(of: Element): void {
  const over = of.getBoundingClientRect().bottom + CLEAR_PX - end();
  if (over > 0) window.scrollBy(0, over);
}

/** Keeps `of`'s end seen for `ms`, frame by frame, while it grows; at once where `ms` is 0. */
export function follow(of: Element, ms: number): void {
  const until = performance.now() + ms;
  const step = () => {
    reveal(of);
    if (performance.now() < until) requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
}
