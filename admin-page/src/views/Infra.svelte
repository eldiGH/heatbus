<!-- The house's wiring (`lib/infra.ts`) as one tree, with no cards: a line a port, a coordinator's ports hanging under
     its own line, which folds them away. Only what is unusual is said: a device runs the release and answers unless
     its line says otherwise. -->
<script lang="ts" module>
  import { SvelteSet } from 'svelte/reactivity';

  /** The coordinators whose ports are folded away, by their paths: kept while the page is open, across its views. */
  const collapsed = new SvelteSet<string>();
</script>

<script lang="ts">
  import { HEALTH_WORDS, health } from '../lib/attention.ts';
  import { degrees, errorWords } from '../lib/format.ts';
  import { type BoardNode, NO_ROOM, below, freeWords, keyOf, placesOf, runs } from '../lib/infra.ts';
  import type { Device } from '../lib/messages.ts';
  import { type Route, href, itemOf } from '../lib/route.ts';
  import { type DeviceUpdate, isFailure, standingWords } from '../lib/updates.ts';
  import { onMount, untrack } from 'svelte';
  import { quartOut } from 'svelte/easing';
  import type { TransitionConfig } from 'svelte/transition';

  import { fold, lasting } from './moves.ts';
  import { LAG, landed } from './travel.ts';
  import Progress from './Progress.svelte';

  let {
    root,
    spare,
    updates,
    release,
  }: {
    root: BoardNode;
    /** Whether a port with nothing on it has a row of its own. */
    spare: boolean;
    /** Each device's update, by its path. */
    updates: ReadonlyMap<string, DeviceUpdate>;
    release: string | null;
  } = $props();

  /** `device`'s update while it does not run the release. */
  function pending(device: Device): DeviceUpdate | null {
    const update = updates.get(device.path);
    return update && update.standing.kind !== 'current' && update.standing.kind !== 'unknown' ? update : null;
  }

  /** What is unusual of `device`: that it does not answer, a firmware that is not the release. */
  function odd(device: Device): string | null {
    if (device.stale) return 'does not answer';
    return device.firmware !== null && device.firmware !== release ? device.firmware : null;
  }

  /** Whether `device` has errors or an update to tell of. */
  function troubled(device: Device): boolean {
    return device.errors.length > 0 || pending(device) !== null;
  }

  /** `parts` that say something, as one line. */
  function said(parts: (string | null | undefined)[]): string {
    return parts.filter((part) => part !== null && part !== undefined).join(' · ');
  }

  /** What a coordinator whose ports are folded away says of them; `null` while they show. */
  function folded(board: BoardNode): string | null {
    if (!collapsed.has(board.device.path)) return null;
    const { devices, unwell } = below(board);
    return `${devices} ${devices === 1 ? 'device' : 'devices'}${unwell > 0 ? `, ${unwell} not well` : ''}`;
  }

  /** How long a coordinator's ports take to go in under its line or come out, ms. */
  const DRAWER_MS = 300;
  const DRAWER_SHORT_PX = 200;
  const DRAWER_MS_PER_PX = 0.45;
  const DRAWER_LONGEST_MS = 620;

  /** How long a drawer of this height takes, ms: a tall one longer, so that it does not move much faster. */
  function drawerMs(height: number): number {
    return Math.min(DRAWER_LONGEST_MS, DRAWER_MS + Math.max(0, height - DRAWER_SHORT_PX) * DRAWER_MS_PER_PX);
  }

  /** The drawer's curve: off quickly and long in settling, with a start just soft enough that a tall one does not jump. */
  function drawerEase(t: number): number {
    return quartOut(t ** 1.2);
  }

  /**
   * Slides in under what is above it and out again, like a drawer: nothing fades or is squeezed, it moves as it is and
   * what is below follows.
   */
  function drawer(node: Element): TransitionConfig {
    const height = node.getBoundingClientRect().height;
    return {
      duration: lasting(drawerMs(height)),
      easing: drawerEase,
      css: (_t, u) => `margin-top: ${-height * u}px; clip-path: inset(${height * u}px -40px 0 -40px);`,
    };
  }

  let places = $derived(placesOf(root, !spare, collapsed));

  /**
   * When the tree's lines are drawn, ms after the page began to come in piece by piece (`views/travel.ts`): from while
   * the first pieces are still landing, and done about when the last of them has, a line a piece and the page's
   * title one more. A line takes no longer than the pieces' lag, and less where the tree is long, so that it is done
   * by then.
   */
  const DRAW_FROM_MS = 140;
  const DRAW_DONE_MS = landed(untrack(() => places.size) + 1);
  const DRAW_STEP_MS = LAG;
  /** How many lines' time the last line's branch takes on top of its place (the `across` animation below). */
  const DRAW_TAIL = 3.5;
  /** The time of a line, and when the first begins, for the tree as it stood when the page came in, ms. */
  const drawn = untrack(() => places.size) + DRAW_TAIL;
  const drawStep = Math.min(DRAW_STEP_MS, (DRAW_DONE_MS - DRAW_FROM_MS) / drawn);
  const drawAfter = DRAW_DONE_MS - drawn * drawStep;
  /** Whether the tree's lines are being drawn: where the page came in piece by piece. */
  let drawing = $state(['left', 'right'].includes(document.documentElement.dataset.way ?? ''));
  onMount(() => {
    if (!drawing) return undefined;
    const timer = setTimeout(
      () => {
        drawing = false;
      },
      DRAW_DONE_MS + 8 * DRAW_STEP_MS,
    );
    return () => {
      clearTimeout(timer);
    };
  });

  /** What a coordinator's line shares with its page, for the way into it (`views/travel.ts`). */
  function shared(board: BoardNode): string {
    return itemOf({ view: 'device', path: board.device.path }) ?? '';
  }

  /** What the line of a device on a port shares with its page, a room unit's as a coordinator's; `null` for any other line. */
  function sharedBy(to: Route | null): string | null {
    return to?.view === 'device' ? itemOf(to) : null;
  }
</script>

<!-- Where a device's update stands. The bar stays one and the same through every message, or it could not glide. -->
{#snippet installing(update: DeviceUpdate | null)}
  {#if update}
    <span class={{ update: true, figures: true, bad: isFailure(update.standing) }}>
      {said([standingWords(update.standing, release), update.pace])}
    </span>
    {#if update.bar !== null}<Progress value={update.bar} />{/if}
  {/if}
{/snippet}

<!-- What a device says of its errors and its update. It stands in one piece that comes in with its line
     (`data-follows`), within the block that holds the trunk beside it: that stays in place and is drawn with the tree. -->
{#snippet state(device: Device)}
  {#if device.errors.length > 0}
    <span class="errors">{errorWords(device.errors)}</span>
  {/if}
  {@render installing(pending(device))}
{/snippet}

<!-- What kind of device a line is of: a coordinator's board with its ports, a room unit's ring around its glass; a warning's triangle where one is expected and none answers; a gap for none. -->
{#snippet kind(of: Device['kind'] | 'missing' | undefined)}
  <svg class={['kind', of === 'missing' && 'warns']} width="22" height="22" viewBox="0 0 24 24" aria-hidden="true">
    {#if of === 'missing'}
      <path d="M12 4.5 20.5 19h-17Z" />
      <path d="M12 10.5v4" />
      <circle class="filled" cx="12" cy="16.6" r="0.6" />
    {:else if of === 'coordinator'}
      <rect x="3" y="5" width="18" height="11" rx="2.5" />
      <path d="M7.5 16v3.5M12 16v3.5M16.5 16v3.5" />
    {:else if of === 'room_unit'}
      <path d="M6 18a8.5 8.5 0 1 1 12 0" />
      <circle class="filled" cx="12" cy="12" r="2" />
    {/if}
  </svg>
{/snippet}

<!-- Folds a coordinator's ports away, and shows them again. -->
{#snippet toggle(board: BoardNode)}
  <button
    type="button"
    class={['toggle', collapsed.has(board.device.path) && 'shut']}
    aria-expanded={!collapsed.has(board.device.path)}
    aria-label="{collapsed.has(board.device.path) ? 'Show' : 'Hide'} what is on its ports"
    onclick={() => {
      if (!collapsed.delete(board.device.path)) collapsed.add(board.device.path);
    }}
  >
    <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true"><path d="M6 9.5l6 6 6-6" /></svg>
  </button>
{/snippet}

<!-- The root's own line. -->
{#snippet top(board: BoardNode)}
  <div class="line">
    <a class="top" href={href({ view: 'device', path: board.device.path })} data-shared="{shared(board)}/card">
      <span class="dot {health(board.device)}" title={HEALTH_WORDS[health(board.device)]}></span>
      {@render kind('coordinator')}
      <span class="who">
        <span class="name" data-shared="{shared(board)}/name">{board.name}</span>
        <span class="note">
          {said([odd(board.device), folded(board), board.manifold])}
        </span>
      </span>
      <span class="figures temp"></span>
      <span class="figures fw">{board.device.firmware}</span>
    </a>
    {@render toggle(board)}
  </div>
  {#if troubled(board.device)}
    <div class={['more', 'beside', !collapsed.has(board.device.path) && 'through']} data-pieces transition:fold>
      <div data-follows>{@render state(board.device)}</div>
    </div>
  {/if}
{/snippet}

<!-- A coordinator's ports, one line each; a coordinator on one has its own under it. -->
{#snippet thin(board: BoardNode)}
  <ul data-pieces>
    {#each runs(board.ports, !spare) as entry, at (keyOf(entry))}
      <li
        class={{ last: at === runs(board.ports, !spare).length - 1 }}
        data-pieces
        transition:fold
        style:--at={places.get(`${board.device.path}/${keyOf(entry)}`)?.at}
        style:--lines={places.get(`${board.device.path}/${keyOf(entry)}`)?.lines}
      >
        {#if 'free' in entry}
          <span class="thin quiet">
            <span class="figures n"></span>
            <span class="dot none"></span>
            {@render kind(undefined)}
            <span class="name">{freeWords(entry.free)}</span>
          </span>
        {:else}
          <div class="line">
            <svelte:element
              this={entry.to ? 'a' : 'span'}
              class={['thin', entry.kind !== 'device' && entry.kind !== 'missing' && 'quiet', entry.board && 'board']}
              href={entry.to ? href(entry.to) : undefined}
              data-shared={sharedBy(entry.to) ? `${sharedBy(entry.to)}/card` : undefined}
            >
              <span class="figures n">{entry.port}</span>
              {#if entry.loose && entry.device && health(entry.device) === 'ok'}
                <span class="dot wait" title={NO_ROOM}></span>
              {:else if entry.device}
                <span class="dot {health(entry.device)}" title={HEALTH_WORDS[health(entry.device)]}></span>
              {:else if entry.kind === 'missing'}
                <span class="dot wait" title="Nothing answers"></span>
              {:else}
                <span class="dot none"></span>
              {/if}
              {@render kind(entry.kind === 'missing' ? 'missing' : entry.device?.kind)}
              <span class="who">
                <span class="name" data-shared={sharedBy(entry.to) ? `${sharedBy(entry.to)}/name` : undefined}>
                  {entry.name}{#if entry.of}<span class={{ of: true, loose: entry.loose }}>{entry.of}</span>{/if}
                </span>
                <span class="note">
                  {said([
                    entry.device ? odd(entry.device) : null,
                    entry.board ? folded(entry.board) : null,
                    entry.board?.manifold,
                  ])}
                </span>
              </span>
              <span class="figures temp">
                {#if entry.device?.readings && !entry.device.stale}{degrees(entry.device.readings.temperature)}{/if}
              </span>
              <span class={['figures', 'fw', entry.device?.firmware !== release && 'differs']}>
                {entry.device?.firmware}
              </span>
            </svelte:element>
            {#if entry.board}{@render toggle(entry.board)}{/if}
          </div>
          {#if entry.device && troubled(entry.device)}
            <div
              class={['more', entry.board && 'beside', !collapsed.has(entry.device.path) && 'through']}
              data-pieces
              transition:fold
            >
              <div data-follows>{@render state(entry.device)}</div>
            </div>
          {/if}
          {#if entry.board && !collapsed.has(entry.board.device.path)}
            <div class="branch" data-pieces transition:drawer>{@render thin(entry.board)}</div>
          {/if}
        {/if}
      </li>
    {/each}
  </ul>
{/snippet}

<div class={['tree', drawing && 'drawing']} data-pieces style:--after="{drawAfter}ms" style:--step="{drawStep}ms">
  <section data-pieces>
    {@render top(root)}
    {#if !collapsed.has(root.device.path)}
      <div data-pieces transition:drawer>{@render thin(root)}</div>
    {/if}
  </section>
</div>

<style>
  .errors {
    font-size: 12.5px;
    color: var(--wait);
  }

  .update {
    font-size: 12.5px;
    color: var(--muted);
  }

  .update.bad {
    color: var(--bad);
  }

  .tree {
    /* A port's line, as high as a finger needs. */
    --row: 50px;
  }

  /* The tree's lines: a trunk down from each coordinator, under its dot or its port's number, and a branch off it to
     each of its ports; the trunk ends at the last. */
  li {
    position: relative;
    padding-left: 22px;
  }

  li::before,
  li::after {
    content: '';
    position: absolute;
    left: 4px;
    width: 14px;
    border: 0 solid color-mix(in srgb, var(--faint) 60%, transparent);
    pointer-events: none;
  }

  /* The trunk past a line, and its branch. */
  li::before {
    top: 0;
    height: 100%;
    border-left-width: 1.5px;
    transition: height var(--move) var(--ease);
  }

  li::after {
    top: calc(var(--row) / 2);
    border-top-width: 1.5px;
  }

  /* At the last line the trunk ends in a bend to it: the last by the list, not by where it stands, as a line that
     leaves is still there, after or before the others, while it closes up. As lines come and go the trunk grows on
     past a line that was the last, and draws back to one that becomes it; the bend and the branch change places only
     where the trunk ends at the line. */
  li.last::before {
    height: calc(var(--row) / 2);
    border-bottom-width: 1.5px;
    border-bottom-left-radius: 6px;
    transition:
      height var(--move) var(--ease),
      border-bottom-width 0s var(--move),
      border-bottom-left-radius 0s var(--move);
  }

  li.last::after {
    visibility: hidden;
    transition: visibility 0s var(--move);
  }

  /* With less motion the trunk is there at once, and so are its bend and its branch. */
  @media (prefers-reduced-motion: reduce) {
    li.last::before,
    li.last::after {
      transition-delay: 0s;
    }
  }

  /* A coordinator's trunk hangs from its dot. */
  .branch {
    padding-left: 24px;
  }

  /* What a line says of its trouble stands under its name, in one place whether its ports show or not. */
  li > .more {
    position: relative;
    padding-left: 75px;
  }

  section > .more {
    position: relative;
    padding-left: 39px;
  }

  /* Beside a coordinator's the trunk runs on from its dot while its ports show, so that it starts right under its line. */
  .more.beside::before {
    content: '';
    position: absolute;
    left: 4px;
    top: 0;
    bottom: 0;
    border-left: 1.5px solid color-mix(in srgb, var(--faint) 60%, transparent);
    opacity: 0;
    transition: opacity var(--quick) var(--ease);
  }

  li > .more.beside::before {
    left: 28px;
  }

  .more.beside.through::before {
    opacity: 1;
  }

  /* As the page comes in, its lines come one by one (`views/travel.ts`), and once they have landed the tree is drawn
     under them from the top down, at one speed: each line's piece of the trunk in its turn, as long as what hangs
     under it, then its branch. */
  .tree.drawing li::before {
    transform-origin: top;
    animation: down calc(var(--lines) * var(--step)) linear calc(var(--after) + var(--at) * var(--step)) backwards;
  }

  .tree.drawing li.last::before {
    animation-duration: var(--step);
  }

  .tree.drawing li::after {
    transform-origin: left;
    animation: across calc(var(--step) * 4) var(--ease) calc(var(--after) + (var(--at) + 0.5) * var(--step)) backwards;
  }

  .tree.drawing .more.beside::before {
    transform-origin: top;
    animation: down var(--step) linear calc(var(--after) + (var(--at, -1) + 1) * var(--step)) backwards;
  }

  @keyframes down {
    from {
      scale: 1 0;
    }
  }

  @keyframes across {
    from {
      scale: 0 1;
    }
  }

  .line {
    display: flex;
    align-items: center;
  }

  .line > .thin,
  .line > .top {
    flex: 1;
    min-width: 0;
  }

  /* In the tree every line leaves the toggle's room at its right, so the columns stand under each other. */
  .line > .thin,
  .line > .top {
    margin-right: 0;
  }

  .line > .thin:last-child {
    margin-right: 28px;
  }

  .toggle {
    flex: none;
    width: 36px;
    height: 36px;
    margin: 0 -8px 0 0;
    display: grid;
    place-items: center;
    color: var(--muted);
    background: none;
    border: 0;
    border-radius: 8px;
    cursor: pointer;
  }

  .toggle:hover {
    color: var(--text);
    background: var(--line);
  }

  .toggle svg {
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
    transition: rotate var(--move) var(--ease);
  }

  .toggle.shut svg {
    rotate: -90deg;
  }

  .kind {
    flex: none;
    margin: 0 -2px;
    fill: none;
    stroke: var(--muted);
    stroke-width: 1.8;
    stroke-linecap: round;
    stroke-linejoin: round;
  }

  .kind .filled {
    fill: var(--muted);
    stroke: none;
  }

  .temp {
    flex: none;
    width: 68px;
    font-size: 16.5px;
    text-align: right;
    color: var(--text);
  }

  .fw {
    flex: none;
    width: 48px;
    font-size: 14.5px;
    text-align: right;
    color: var(--faint);
  }

  .fw.differs {
    color: var(--wait);
  }

  .thin.board .name {
    font-weight: 650;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .top {
    min-height: var(--row);
    margin: 0 -8px;
    padding: 0 8px;
    display: flex;
    align-items: center;
    gap: 10px;
    border-radius: 8px;
  }

  .top .name {
    font-size: 18.5px;
  }

  .note {
    margin-left: auto;
    font-size: 14.5px;
    color: var(--muted);
    white-space: nowrap;
  }

  .thin {
    min-height: var(--row);
    margin: 0 -8px;
    font-size: 17px;
    padding: 0 8px;
    display: flex;
    align-items: center;
    gap: 10px;
    border-radius: 8px;
  }

  /* A line answers the pointer as the page's other rows do: its ground comes and goes, and is darker under a press. */
  .thin,
  .top,
  .toggle {
    transition:
      background var(--quick) var(--ease),
      color var(--quick) var(--ease);
  }

  a.thin:hover,
  .top:hover {
    background: var(--surface-2);
  }

  a.thin:active,
  .top:active {
    background: var(--line);
  }

  .thin .n {
    flex: none;
    width: 18px;
    font-size: 14.5px;
    color: var(--faint);
    text-align: right;
  }

  .thin .name {
    font-weight: 500;
  }

  .thin.quiet .name {
    font-weight: 400;
    color: var(--faint);
  }

  .of {
    margin-left: 10px;
    font-size: 15px;
    font-weight: 400;
    color: var(--muted);
  }

  .kind.warns {
    stroke: var(--wait);
  }

  .of.loose {
    color: var(--wait);
  }

  .dot.none {
    background: none;
  }

  .more {
    padding: 0 0 6px 24px;
  }

  .more > div {
    display: flex;
    flex-direction: column;
  }

  /* A line's name and what is said of it: beside each other, and on a narrow screen the words under the name. */
  .who {
    display: contents;
  }

  @media (width < 720px) {
    .fw {
      display: none;
    }

    .who {
      flex: 1;
      min-width: 0;
      display: flex;
      flex-direction: column;
    }

    .who .name,
    .who .note {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      line-height: 1.25;
    }

    .who .note {
      margin-left: 0;
      font-size: 13px;
    }
  }
</style>
