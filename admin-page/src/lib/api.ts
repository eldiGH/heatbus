// The root's HTTP routes the page calls (`heatbus_node::admin`, "Routes" in
// docs/notes/admin-page.md). The session is an `HttpOnly` cookie, so the page
// never sees it: it only learns, by the answers, whether one holds.

/** Whether the session holds, or why the root cannot say. */
export type SessionState =
  | { kind: 'held' }
  | { kind: 'none' }
  /** 503: the root has no clock, key or password yet; `reason` is its text. */
  | { kind: 'unavailable'; reason: string }
  /** No answer: the root restarts, or the network is down. */
  | { kind: 'unreachable' };

/** What a login came to. */
export type LoginResult =
  | { kind: 'ok' }
  | { kind: 'wrong' }
  /** 429: wrong too often; the next try in this many seconds. */
  | { kind: 'wait'; seconds: number }
  /** Any other refusal, with the root's own text. */
  | { kind: 'refused'; reason: string }
  | { kind: 'unreachable' };

/** What a logout came to. */
export type LogoutResult =
  /** Done, or no session held anyway (401). */
  | { kind: 'done' }
  /** Nobody was logged out: the root refused, with its text, or did not answer. */
  | { kind: 'failed'; reason: string };

/**
 * The longest a request waits for its answer. Above the worst the root takes:
 * a handshake (1.7 s), a wait for a free connection (2 s) and a login's
 * password check (0.6 s). Without it a root that is off keeps a request
 * waiting for the browser's own limit, a minute or more.
 */
export const REQUEST_TIMEOUT_MS = 10_000;

/** The request's answer, or `null` where none came in time. */
async function send(path: string, init?: RequestInit): Promise<Response | null> {
  try {
    return await fetch(path, {
      credentials: 'same-origin',
      cache: 'no-store',
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      ...init,
    });
  } catch {
    return null;
  }
}

/**
 * The root's text for a refusal: its body where that is plain text, as the
 * admin page's answers are, else its status (the busy answer is a whole HTML
 * page).
 */
export async function reason(response: Response): Promise<string> {
  const plain = response.headers.get('Content-Type')?.startsWith('text/plain') ?? false;
  const text = plain ? (await response.text().catch(() => '')).trim() : '';
  return text || `${response.status} ${response.statusText}`.trim();
}

/** Whether a session holds (`GET /session`): a browser hides the feed's refusal. */
export async function session(): Promise<SessionState> {
  const response = await send('/session');
  if (!response) return { kind: 'unreachable' };
  if (response.status === 204) return { kind: 'held' };
  if (response.status === 401) return { kind: 'none' };
  return { kind: 'unavailable', reason: await reason(response) };
}

/** The seconds a 429's `Retry-After` asks for, at least 1. */
export function retryAfter(header: string | null): number {
  const seconds = Number.parseInt(header ?? '', 10);
  return Number.isFinite(seconds) && seconds > 0 ? seconds : 1;
}

/** Log in with `password` (`POST /login`, a form, as a plain `<form>` sends). */
export async function login(password: string): Promise<LoginResult> {
  const response = await send('/login', {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams({ password }).toString(),
  });
  if (!response) return { kind: 'unreachable' };
  switch (response.status) {
    case 204:
      return { kind: 'ok' };
    case 401:
      return { kind: 'wrong' };
    case 429:
      return { kind: 'wait', seconds: retryAfter(response.headers.get('Retry-After')) };
    default:
      return { kind: 'refused', reason: await reason(response) };
  }
}

/** Log this browser out, or every browser (`POST /logout`, `/logout-everywhere`). */
export async function logout(everywhere: boolean): Promise<LogoutResult> {
  const response = await send(everywhere ? '/logout-everywhere' : '/logout', { method: 'POST' });
  if (!response) return { kind: 'failed', reason: 'The coordinator does not answer.' };
  if (response.status === 204 || response.status === 401) return { kind: 'done' };
  return { kind: 'failed', reason: await reason(response) };
}
