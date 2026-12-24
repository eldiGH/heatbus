// What the service worker (`worker/sw.ts`) answers a navigation with: the root's page from the network, or, where that
// does not come, a page of its own that says so and tries again by itself. That page needs nothing from the network. This
// module uses only what a page and a worker both have, so `node --test` runs it.

/**
 * How long a navigation waits for the head of its answer. A proxy that keeps to the root's two connections holds a
 * third request until one is free, and says nothing meanwhile. As the page's own requests (`REQUEST_TIMEOUT_MS`).
 */
export const NAVIGATION_MS = 10_000;
/** How long the offline page waits before it tries again, ms. */
export const AGAIN_MS = 10_000;

/** Why the root's page did not come. */
export type Offline =
  /** Nothing answered: no network, or not the one the root is on. */
  | 'unreachable'
  /** The root did not answer in time, or a proxy says so for it. */
  | 'silent';

/** What a proxy answers for a root it cannot reach, or that does not answer it. The root's own 503 is not one. */
const GATEWAY: readonly number[] = [502, 504];

/** What answering a navigation does in the world. */
export interface NavigationEffects {
  /** Ask the network for the page, until `signal` ends it. */
  load: (signal: AbortSignal) => Promise<Response>;
  /** Run `f` in `ms`; the returned function cancels it. */
  after: (ms: number, f: () => void) => () => void;
}

/** The answer to a navigation: the network's, or the offline page, with the mark `icon` (an SVG's text). */
export async function navigated({ load, after }: NavigationEffects, icon: string): Promise<Response> {
  const limit = new AbortController();
  const cancel = after(NAVIGATION_MS, () => {
    limit.abort();
  });
  try {
    const response = await load(limit.signal);
    return GATEWAY.includes(response.status) ? offline('silent', icon) : response;
  } catch {
    return offline(limit.signal.aborted ? 'silent' : 'unreachable', icon);
  } finally {
    // Only the head is waited for: the body may take its time.
    cancel();
  }
}

/** The offline page as an answer. */
function offline(why: Offline, icon: string): Response {
  return new Response(offlinePage(why, icon), {
    status: 503,
    headers: {
      'Content-Type': 'text/html; charset=utf-8',
      'Cache-Control': 'no-store',
      'Content-Security-Policy':
        "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'",
    },
  });
}

/** What the offline page says. */
function words(why: Offline): { title: string; text: string } {
  switch (why) {
    case 'unreachable':
      return {
        title: 'The heating cannot be reached',
        text: 'This device may be offline, or not on the network the heating is on.',
      };
    case 'silent':
      return {
        title: 'The root coordinator does not answer',
        text: 'It may be restarting, busy with other open pages, or without power.',
      };
  }
}

/**
 * The offline page, in the colours of `app.css`. It tries again by a script, not by `<meta http-equiv="refresh">` and a
 * link: to an address with a fragment, which is where one is in the page, Chrome takes that refresh for a jump within
 * the page and loads nothing (24.12.2026), and a link would lose the fragment. A reload loads, and keeps it.
 * Where nobody looks at it, it waits until somebody does: else an app left on it would ask for the page for good.
 */
export function offlinePage(why: Offline, icon: string): string {
  const { title, text } = words(why);
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="color-scheme" content="light dark">
<meta name="theme-color" content="#f5f3ef" media="(prefers-color-scheme: light)">
<meta name="theme-color" content="#12110f" media="(prefers-color-scheme: dark)">
<title>heatbus</title>
<style>
:root { color-scheme: light dark; --bg: #f5f3ef; --text: #1d1b18; --muted: #6e6860; --line: #dedbd6 }
@media (prefers-color-scheme: dark) { :root { --bg: #12110f; --text: #f3f0ea; --muted: #a59e94; --line: #35322e } }
body { margin: 0; min-height: 100dvh; display: grid; place-items: center; font: 15px/1.5 system-ui, sans-serif;
  color: var(--text); background: var(--bg) }
main { max-width: 360px; padding: 24px; text-align: center }
svg { width: 52px }
h1 { margin: 16px 0 6px; font-size: 20px }
p { margin: 0; color: var(--muted) }
button { margin-top: 18px; padding: 9px 16px; font: inherit; color: inherit; background: none; cursor: pointer;
  border: 1px solid var(--line); border-radius: 999px }
</style>
</head>
<body><main>
${icon.trim()}
<h1>${title}</h1>
<p>${text} This page tries again by itself.</p>
<button type="button">Try again</button>
</main>
<script>
const again = () => location.reload();
document.querySelector('button').onclick = again;
const retry = () => {
  if (document.hidden) document.addEventListener('visibilitychange', again);
  else again();
};
setTimeout(retry, ${AGAIN_MS});
</script>
</body>
</html>
`;
}
