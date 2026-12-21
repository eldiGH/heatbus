import assert from 'node:assert/strict';
import { beforeEach, test } from 'node:test';

import { go } from './travel.ts';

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

  readonly document = {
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
  Object.assign(globalThis, { document: page.document, window: { innerHeight: 100 } });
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

test('a change without motion ends the one under way', () => {
  go({ way: 1, item: null, change: nothing });
  go({ way: 0, item: null, change: nothing });
  assert.deepEqual(
    page.begun.map(({ skipped }) => skipped),
    [true],
  );
});
