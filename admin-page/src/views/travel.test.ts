import assert from 'node:assert/strict';
import { beforeEach, test } from 'node:test';

import { go } from './travel.ts';

/** A piece of the new view: what it is marked with, where it is, and how it was told to come in. */
interface Piece {
  told: string | null;
  readonly dataset: Record<string, string>;
  getBoundingClientRect(): { top: number; bottom: number };
  animate(frames: { translate: string }[], timing: { delay: number }): void;
}

/** A piece that begins `top` px down the screen. */
function piece(top: number): Piece {
  return {
    told: null,
    dataset: {},
    getBoundingClientRect: () => ({ top, bottom: top + 30 }),
    animate([first], { delay }) {
      this.told = `${first?.translate} after ${delay}`;
    },
  };
}

/** What `go` needs of a page: the elements two views share, and a browser that takes its picture when told to. */
class Page {
  readonly root = {
    dataset: {} as Record<string, string>,
    style: { setProperty: () => undefined, removeProperty: () => undefined },
  };
  readonly cards = new Map(
    ['room-3', 'room-7'].map((item) => [
      `[data-shared="${item}/card"]`,
      {
        dataset: { shared: `${item}/card` },
        style: { viewTransitionName: '' },
        getBoundingClientRect: () => ({ top: 0, bottom: 10 }),
      },
    ]),
  );
  /** The transitions begun, each with what the browser calls once it has its picture. */
  readonly begun: { update: () => Promise<void>; skipped: boolean }[] = [];

  /** What the new view holds, by where it begins on the screen, px, and how it was told to come in. */
  readonly pieces = [-50, 0, 40, 200].map(piece);
  readonly window = { innerHeight: 100, innerWidth: 1400 };

  readonly document = {
    querySelectorAll: () => this.pieces,
    documentElement: this.root,
    querySelector: (selector: string) => this.cards.get(selector) ?? null,
    startViewTransition: (update: () => Promise<void>) => {
      const transition = { update, skipped: false };
      this.begun.push(transition);
      return {
        ready: Promise.resolve(),
        finished: new Promise(() => undefined),
        skipTransition: () => {
          transition.skipped = true;
        },
      };
    },
  };

  named(): string[] {
    return [...this.cards.values()].filter((card) => card.style.viewTransitionName).map((card) => card.dataset.shared);
  }
}

let page: Page;

beforeEach(() => {
  page = new Page();
  Object.assign(globalThis, {
    document: page.document,
    window: page.window,
  });
});

const nothing = () => Promise.resolve();

test('a change overtaken before the browser had its picture leaves the next one its names', async () => {
  go({ way: 1, item: 'room-3', change: nothing });
  go({ way: 1, item: 'room-7', change: nothing });
  // The browser calls it all the same, though it has ended the transition.
  await page.begun[0]?.update();
  assert.deepEqual(page.named(), ['room-7/card']);
  assert.equal(page.root.dataset.way, 'grow');
});

test('what is on the screen comes in piece by piece, on a phone from less far', async () => {
  const told = async () => {
    go({ way: 1, item: null, change: nothing });
    await nothing();
    return page.pieces.map(({ told }) => told);
  };
  assert.deepEqual(await told(), [null, '150px after 20', '150px after 65', null]);
  page.window.innerWidth = 400;
  assert.deepEqual(await told(), [null, '100px after 20', '100px after 65', null]);
});

test('a piece that follows comes in with the one before it', async () => {
  const [, , under] = page.pieces;
  assert.ok(under);
  under.dataset.follows = '';
  go({ way: 1, item: null, change: nothing });
  await nothing();
  assert.deepEqual(
    page.pieces.map(({ told }) => told),
    [null, '150px after 20', '150px after 20', null],
  );
});

test('many pieces each come in their turn, closer together, within the same time', async () => {
  page.pieces.splice(0, page.pieces.length, ...Array.from({ length: 19 }, (_, at) => piece(at * 5)));
  go({ way: 1, item: null, change: nothing });
  await nothing();
  assert.deepEqual(
    [0, 1, 2, 18].map((at) => page.pieces[at]?.told),
    ['150px after 20', '150px after 50', '150px after 80', '150px after 560'],
  );
});

test('a page that grows out of its tile does not come in piece by piece', async () => {
  go({ way: 1, item: 'room-3', change: nothing });
  await nothing();
  assert.ok(page.pieces.every(({ told }) => told === null));
});

test('a change without motion ends the one under way', () => {
  go({ way: 1, item: null, change: nothing });
  go({ way: 0, item: null, change: nothing });
  assert.deepEqual(
    page.begun.map(({ skipped }) => skipped),
    [true],
  );
});
