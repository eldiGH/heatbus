import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';

import { type Answer, type Root, type State, type Stopped, Upload, installWords, readRelease } from './upload.ts';

const IMAGE = 'heatbus '.repeat(100);

/** A release file of `image`, its head made for `signed`. */
function file(image = IMAGE, signed = IMAGE, version = '0.128'): Blob {
  const hash = createHash('sha256').update(signed).digest('hex');
  const head = `heatbus release signature 1\nversion ${version}\nsize ${signed.length}\nsha256 ${hash}\n`;
  return new Blob([`${head}signature ${'0a'.repeat(64)}\n\n`, image]);
}

/** A root that answers as told, and what it was asked. */
class Fake implements Root {
  heads: string[] = [];
  sent: Blob[] = [];
  aborted = false;
  checks: Answer = { kind: 'taken' };
  stops: Stopped = 'stopped';
  /** Ends the send under way. */
  end: (answer: Answer) => void = () => undefined;

  check(head: string): Promise<Answer> {
    this.heads.push(head);
    return Promise.resolve(this.checks);
  }

  stop(): Promise<Stopped> {
    assert.ok(!this.aborted, 'told before the connection is broken off');
    return Promise.resolve(this.stops);
  }

  send(sent: Blob, signal: AbortSignal): Promise<Answer> {
    this.sent.push(sent);
    return new Promise((resolve) => {
      this.end = resolve;
      signal.addEventListener('abort', () => {
        this.aborted = true;
        resolve({ kind: 'broken' });
      });
    });
  }
}

/** Let what is waiting run. */
const settle = () => new Promise((resolve) => setImmediate(resolve));

async function chosen(root: Root): Promise<Upload> {
  const upload = new Upload(root);
  await upload.choose(file());
  assert.equal(upload.state.kind, 'chosen');
  return upload;
}

test('a release file is read: its version, and its head for the root', async () => {
  const read = await readRelease(file());
  assert.ok(read.kind === 'release');
  assert.equal(read.release.version, '0.128');
  assert.ok(read.release.head.endsWith('\n\n'));
  assert.equal(read.release.head.length + IMAGE.length, file().size);
  // A minor is of up to four digits: 0.255 is followed by 0.256.
  const later = await readRelease(file(IMAGE, IMAGE, '0.4095'));
  assert.ok(later.kind === 'release');
  assert.equal(later.release.version, '0.4095');
});

test('any other file is told apart from a broken release', async () => {
  const reason = async (blob: Blob) => {
    const read = await readRelease(blob);
    assert.ok(read.kind === 'bad');
    return read.reason;
  };
  assert.match(await reason(new Blob(['PK\u0003\u0004 a zip'])), /not a heatbus release file/);
  assert.match(await reason(new Blob([])), /not a heatbus release file/);
  assert.match(await reason(file(IMAGE.slice(1))), /not whole/);
  assert.match(await reason(file(IMAGE.replace('h', 'H'))), /damaged/);
});

test('what installing means is said against what the root runs', () => {
  assert.match(installWords('0.128', '0.127'), /^It replaces 0\.127/);
  assert.match(installWords('1.0', '0.127'), /^It replaces/);
  assert.match(installWords('0.99', '0.127'), /older than 0\.127/, 'by its numbers, not its text');
  assert.match(installWords('0.127', '0.127'), /runs this release already/);
  assert.match(installWords('0.128', null), /Every device/);
});

test('a release is checked, sent whole, and left to the feed once taken', async () => {
  const root = new Fake();
  const upload = await chosen(root);
  const kinds: State['kind'][] = [];
  upload.subscribe((state) => kinds.push(state.kind));
  const done = upload.install();
  await settle();
  assert.equal(root.sent[0]?.size, file().size);
  root.end({ kind: 'taken' });
  await done;
  assert.deepEqual(kinds, ['chosen', 'checking', 'sending', 'idle']);
});

test('a release the root would not take is never sent, and says why', async () => {
  const root = new Fake();
  root.checks = { kind: 'refused', reason: 'the release is not signed with the release key' };
  const upload = await chosen(root);
  await upload.install();
  assert.equal(root.sent.length, 0);
  assert.ok(upload.state.kind === 'failed');
  assert.equal(upload.state.reason, 'The release is not signed with the release key.');
  // And again, once whatever it was is over.
  root.checks = { kind: 'taken' };
  void upload.install();
  await settle();
  assert.equal(upload.state.kind, 'sending');
});

test('an upload that breaks off can be tried again', async () => {
  const root = new Fake();
  const upload = await chosen(root);
  const done = upload.install();
  await settle();
  root.end({ kind: 'broken' });
  await done;
  assert.ok(upload.state.kind === 'failed');
  assert.match(upload.state.reason, /broke off/);
  assert.notEqual(upload.state.release, null);
});

test('a stop tells the root, then breaks the send off, whose late answer changes nothing', async () => {
  const root = new Fake();
  const upload = await chosen(root);
  const done = upload.install();
  await settle();
  await upload.choose(file());
  assert.equal(upload.state.kind, 'sending', 'no other file meanwhile');
  upload.cancel();
  assert.equal(upload.state.kind, 'sending', 'what is being sent is stopped, not put away');
  await upload.stop();
  await done;
  assert.ok(root.aborted);
  assert.equal(upload.state.kind, 'idle');
});

test('a stop that came too late, or was not heard, is not said to have worked', async () => {
  for (const [stops, words] of [
    ['late', /could not stop it/],
    ['lost', /may still install/],
  ] as const) {
    const root = new Fake();
    root.stops = stops;
    const upload = await chosen(root);
    void upload.install();
    await settle();
    await upload.stop();
    assert.ok(upload.state.kind === 'failed');
    assert.match(upload.state.reason, words);
    assert.equal(upload.state.release, null);
  }
});

test('a file put away while the root is asked is not sent', async () => {
  const root = new Fake();
  const upload = await chosen(root);
  const done = upload.install();
  upload.cancel();
  await done;
  assert.equal(root.sent.length, 0);
  assert.equal(upload.state.kind, 'idle');
});

test('a file that is no release leaves nothing to install', async () => {
  const root = new Fake();
  const upload = new Upload(root);
  await upload.choose(new Blob(['hello']));
  assert.ok(upload.state.kind === 'failed');
  await upload.install();
  assert.equal(root.heads.length, 0);
});
