// The root's HTTP routes the page calls (`heatbus_node::admin`, "Routes" in
// docs/notes/admin-page.md). The session is an `HttpOnly` cookie, so the page
// never sees it: it only learns, by the answers, whether one holds.

import type { Answer } from './upload.ts';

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

/** The longest a certificate may take: the root stores it once its lines are quiet, within 20 s. */
const CERTIFICATE_TIMEOUT_MS = 30_000;

/** What a certificate sent, or taken back, came to. */
export type CertificateResult =
  | { kind: 'ok' }
  /** 401: the session ended, and nothing changed. */
  | { kind: 'ended' }
  /** Any other refusal, with the root's own text. */
  | { kind: 'refused'; reason: string }
  /** No answer: it may have changed or not. */
  | { kind: 'unreachable' };

/** What a change of the password came to. */
export type PasswordResult =
  | { kind: 'ok' }
  /** 422: the current password is wrong. */
  | { kind: 'wrong' }
  /** 429: wrong too often; the next try in this many seconds. */
  | { kind: 'wait'; seconds: number }
  /** 401: the session ended, and nothing changed. */
  | { kind: 'ended' }
  /** Any other refusal, with the root's own text. */
  | { kind: 'refused'; reason: string }
  /** No answer: it may have changed or not. */
  | { kind: 'unreachable' };

/** What a logout came to. */
export type LogoutResult =
  /** Done, or no session held anyway (401). */
  | { kind: 'done' }
  /** Nobody was logged out: the root refused, with its text, or did not answer. */
  | { kind: 'failed'; reason: string };

/**
 * The longest a request waits for its answer. Above the worst the root takes:
 * a handshake (1.7 s), a wait for a free connection (4 s) and a change
 * of the password (1.2 s). Without it a root that is off keeps a request
 * waiting for the browser's own limit, a minute or more.
 */
export const REQUEST_TIMEOUT_MS = 10_000;

/** The files a page's entry loads, as it names them. */
const ASSET = /(?:src|href)="((?:\.?\/)?assets\/[^"]+)"/g;

/**
 * Whether the root hands out its page now, rather than that it is busy, with the files it loads. Each answer is read
 * to its end, so that one connection serves them all, and the reload after them too: the files are then the browser's
 * own, as they never change under their names.
 */
export async function pageServed(): Promise<boolean> {
  const page = await whole('/', 'no-store');
  if (page === null) return false;
  for (const [, path] of page.matchAll(ASSET)) {
    if (path !== undefined && (await whole(path, 'default')) === null) return false;
  }
  return true;
}

/** The text of the answer to `path`, read to its end; `null` where it is refused or does not come. */
async function whole(path: string, cache: RequestCache): Promise<string | null> {
  const response = await send(path, { cache });
  return response?.ok ? await response.text().catch(() => null) : null;
}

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

/** The text the root answers `path` with; `null` where it has none there (404), `undefined` where no answer came or
 * it refused. */
export async function text(path: string): Promise<string | null | undefined> {
  const response = await send(path);
  if (response?.status === 404) return null;
  return response?.ok ? await response.text().catch(() => undefined) : undefined;
}

/** Why the root is busy: it serves two connections at once, and a page open anywhere keeps one. */
export const BUSY = 'The page is open in too many places at once. Close it in another tab or on another device.';

/**
 * The root's text for a refusal: its body where that is plain text, as the
 * admin page's answers are. A 503 that is not is the busy answer, a whole HTML
 * page; any other, its status.
 */
export async function reason(response: Response): Promise<string> {
  const plain = response.headers.get('Content-Type')?.startsWith('text/plain') ?? false;
  const text = plain ? (await response.text().catch(() => '')).trim() : '';
  if (!plain && response.status === 503) return BUSY;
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

/** Send `fields` to `path` as a plain `<form>` does. */
function sendForm(path: string, fields: Record<string, string>): Promise<Response | null> {
  return send(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams(fields).toString(),
  });
}

/** Log in with `password` (`POST /login`). */
export async function login(password: string): Promise<LoginResult> {
  const response = await sendForm('/login', { password });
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

/**
 * Change the password from `current` to `next` (`POST /password`): every other browser is logged out, this one gets a
 * new cookie.
 */
export async function changePassword(current: string, next: string): Promise<PasswordResult> {
  const response = await sendForm('/password', { password: current, new: next });
  if (!response) return { kind: 'unreachable' };
  switch (response.status) {
    case 204:
      return { kind: 'ok' };
    case 401:
      return { kind: 'ended' };
    case 422:
      return { kind: 'wrong' };
    case 429:
      return { kind: 'wait', seconds: retryAfter(response.headers.get('Retry-After')) };
    default:
      return { kind: 'refused', reason: await reason(response) };
  }
}

/** Send `pem` as the root's own certificate, or have it forget the one it has (`POST /certificate`, `/remove`). */
export async function setCertificate(pem: string | null): Promise<CertificateResult> {
  const response = await (pem === null
    ? send('/certificate/remove', { method: 'POST' })
    : send('/certificate', { method: 'POST', body: pem, signal: AbortSignal.timeout(CERTIFICATE_TIMEOUT_MS) }));
  if (!response) return { kind: 'unreachable' };
  if (response.status === 204) return { kind: 'ok' };
  if (response.status === 401) return { kind: 'ended' };
  return { kind: 'refused', reason: await reason(response) };
}

/** What `response` to a release, or to its head, says; none is a connection that broke. */
async function releaseAnswer(response: Response | null): Promise<Answer> {
  if (!response) return { kind: 'broken' };
  if (response.status === 204) return { kind: 'taken' };
  return { kind: 'refused', reason: await reason(response) };
}

/** Whether the root would take the release whose file's head is `head` (`POST /release/check`). */
export async function checkRelease(head: string): Promise<Answer> {
  return releaseAnswer(await send('/release/check', { method: 'POST', body: head }));
}

/**
 * The longest a release may take: a minute or so on the bench. The root ends an upload that stands still after 10 s;
 * this is for a root that is gone without a word.
 */
export const RELEASE_TIMEOUT_MS = 300_000;

/** Send the release `file` (`POST /release`): answered once the root has it whole and checked. */
export async function sendRelease(file: Blob, signal: AbortSignal): Promise<Answer> {
  const ends = AbortSignal.any([signal, AbortSignal.timeout(RELEASE_TIMEOUT_MS)]);
  return releaseAnswer(await send('/release', { method: 'POST', body: file, signal: ends }));
}

/** Log this browser out, or every browser (`POST /logout`, `/logout-everywhere`). */
export async function logout(everywhere: boolean): Promise<LogoutResult> {
  const response = await send(everywhere ? '/logout-everywhere' : '/logout', { method: 'POST' });
  if (!response) return { kind: 'failed', reason: 'The coordinator does not answer.' };
  if (response.status === 204 || response.status === 401) return { kind: 'done' };
  return { kind: 'failed', reason: await reason(response) };
}
