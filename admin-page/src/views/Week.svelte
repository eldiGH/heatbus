<!-- A room's week of levels (`lib/week.ts`): its levels in a row, each with its colour and its temperature, and each
     day a bar of its 24 hours, blank where Normal applies and in a level's colour where that level does. A level is
     chosen to paint with; with a mouse, dragging across a day's bar paints it. A day opens to its periods, each with
     its times and its level, and can be copied to other days. Changes are a draft until saved, and the whole week
     is then sent at once, its levels with it. -->
<script lang="ts">
  import type { Drafts } from '../lib/drafts.ts';
  import { degrees } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import {
    DAYS,
    DAY_CELLS,
    DAY_NAMES,
    type KeyedPeriod,
    NORMAL,
    type Period,
    type Week,
    changeWords,
    clockOf,
    copied,
    freeLevel,
    keyed,
    levelValue,
    levelsInUse,
    moved,
    newValue,
    painted,
    periods,
    roomFor,
    withLevel,
    withoutLevel,
  } from '../lib/week.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import Stepper from './Stepper.svelte';
  import { appear, fold } from './moves.ts';

  let {
    zone,
    live,
    drafts,
    now,
  }: {
    zone: Zone;
    /** The time by the root's clock, else this browser's, in ms since the Unix epoch. */
    now: number;
    /** Whether the feed is open: nothing can be read or saved while it is not. */
    live: boolean;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const editor = drafts.week(zone.zone);

  /** The week shown: as edited, else as the root holds it. */
  let week = $derived($editor.draft ?? $editor.saved);
  /** The levels in use beside Normal, each with its temperature. */
  let levels = $derived(week ? levelsInUse(week).map((level) => ({ level, value: levelValue(week, level) ?? 0 })) : []);
  /** Where the levels in use were last changed from, as the root noted it: those of which it noted anything. */
  let changes = $derived(
    [{ level: NORMAL, value: zone.normal }, ...levels].flatMap(({ level, value }) => {
      const change = $editor.changed[level];
      return change ? [{ level, value, words: changeWords(change, now) }] : [];
    }),
  );
  /** The periods last shown, by day, for each to keep its key (`keyed`). */
  let last: KeyedPeriod[][] = [];
  let days = $derived.by(() => {
    if (!week) return [];
    last = DAY_NAMES.map((_, day) => keyed(last[day] ?? [], periods(week, day)));
    return last.map((periods, day) => ({ name: DAY_NAMES[day] ?? '', day, periods }));
  });
  let locked = $derived(!live || $editor.busy === 'saving');

  /** The level chosen to paint with; `null` until one is chosen: then the first in use. */
  let chosen = $state<number | null>(null);
  /** The level a drag paints, and a new period is on: the chosen one while it is in use, else the first there is. */
  let brush = $derived(
    chosen !== null && (chosen === NORMAL || levels.some(({ level }) => level === chosen))
      ? chosen
      : (levels[0]?.level ?? null),
  );
  /** The day whose periods are open. */
  let open = $state<number | null>(null);
  /** A stretch being dragged over a day's bar with the mouse, its two ends as cells. */
  let drag = $state<{ day: number; a: number; b: number } | null>(null);
  /** A drag just ended on a bar: the click that follows it opens nothing. */
  let dragged = false;

  const HOURS = [0, 6, 12, 18, 24];
  /** The cells a period may start at, and end at. */
  const STARTS = Array.from({ length: DAY_CELLS }, (_, cell) => cell);

  /** `from` with a level added, at a setback no level has yet, and its number; `null` where every level is in use. */
  function added(from: Week): { week: Week; level: number } | null {
    const level = freeLevel(from);
    if (level === null) return null;
    return { week: withLevel(from, level, newValue(from, zone.normal, zone.min, zone.max)), level };
  }

  /** `from` and the level to paint it with: the brush, or, with no level but Normal yet, a first one, added. */
  function toPaint(from: Week): { week: Week; level: number } | null {
    return brush === null ? added(from) : { week: from, level: brush };
  }

  /** The cell of a day's bar under the pointer. */
  function cellAt(event: PointerEvent): number {
    const bar = event.currentTarget as HTMLElement;
    const box = bar.getBoundingClientRect();
    const cell = Math.floor(((event.clientX - box.left) / box.width) * DAY_CELLS);
    return Math.min(DAY_CELLS - 1, Math.max(0, cell));
  }

  function down(event: PointerEvent, day: number) {
    if (event.pointerType !== 'mouse' || event.button !== 0 || locked || !week) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    const cell = cellAt(event);
    drag = { day, a: cell, b: cell };
  }

  function move(event: PointerEvent) {
    if (drag) drag.b = cellAt(event);
  }

  function up() {
    const ended = drag;
    drag = null;
    if (!ended || !week || ended.a === ended.b) return;
    // The click comes at once, if at all: released off the bar, none does.
    dragged = true;
    setTimeout(() => {
      dragged = false;
    });
    const from = Math.min(ended.a, ended.b);
    const to = Math.max(ended.a, ended.b) + 1;
    const paint = toPaint(week);
    if (!paint) return;
    chosen = paint.level;
    editor.edit(painted(paint.week, ended.day, from, to, paint.level));
    open = ended.day;
  }

  function toggle(day: number) {
    if (dragged) {
      dragged = false;
      return;
    }
    open = open === day ? null : day;
  }

  function change(day: number, was: Period, now: Period) {
    if (week) editor.edit(moved(week, day, was, now));
  }

  function remove(day: number, period: Period) {
    if (week) editor.edit(painted(week, day, period.from, period.to, NORMAL));
  }

  function add(day: number) {
    const room = week && roomFor(week, day);
    // Normal, chosen to erase with, makes no period: the first level does, added where there is none yet.
    const first = levels[0]?.level;
    const paint =
      week && (brush !== NORMAL ? toPaint(week) : first === undefined ? added(week) : { week, level: first });
    if (!room || !paint) return;
    chosen = paint.level;
    editor.edit(painted(paint.week, day, room.from, room.to, paint.level));
  }

  function copy(day: number, to: readonly number[]) {
    if (week) editor.edit(copied(week, day, to));
  }

  function addLevel() {
    const more = week && added(week);
    if (!more) return;
    chosen = more.level;
    editor.edit(more.week);
  }

  function setLevel(level: number, value: number) {
    if (week) editor.edit(withLevel(week, level, value));
  }

  function removeLevel(level: number) {
    if (week) editor.edit(withoutLevel(week, level));
  }

  /** Whether `other` holds what `day` does. */
  function alike(day: number, other: number): boolean {
    return week !== null && JSON.stringify(periods(week, day)) === JSON.stringify(periods(week, other));
  }

  /** Where a period lies along its day's bar, in percent. */
  function left(cell: number): string {
    return `${(cell / DAY_CELLS) * 100}%`;
  }

  /** The colour of `level`, fixed for its number (`app.css`). */
  function colour(level: number): string {
    return `var(--level-${level})`;
  }

  /** The temperature of `level` in the week shown. */
  function valueOf(level: number): number {
    return (week && levelValue(week, level)) ?? zone.normal;
  }

  /** A day in words, for a screen reader. */
  function words(day: (typeof days)[number]): string {
    if (day.periods.length === 0) return `${day.name}: the normal temperature all day`;
    const said = day.periods.map((p) => `${degrees(valueOf(p.level))} from ${clockOf(p.from)} to ${clockOf(p.to)}`);
    return `${day.name}: ${said.join(', ')}`;
  }

  function value(event: Event): number {
    return Number((event.currentTarget as HTMLSelectElement).value);
  }
</script>

<section class="card week">
  <div class="top">
    <div>
      <div class="label">Week</div>
      <p class="hint">
        Blank is Normal, {degrees(zone.normal)}. Every other level has its colour and its temperature, which applies in
        each of its half hours.
      </p>
    </div>
    <Said sign={$editor.said} />
  </div>

  {#if week}
    <div class="part" transition:fold>
      <ul class="levels" aria-label="Levels">
        <li class="level">
          <button
            type="button"
            class="swatch normal"
            aria-label="Normal: erase with it"
            aria-pressed={brush === NORMAL}
            disabled={locked}
            onclick={() => {
              chosen = NORMAL;
            }}
          ></button>
          <span class="about">Normal <span class="figures">{degrees(zone.normal)}</span></span>
        </li>
        {#each levels as { level, value: degreesNow } (level)}
          <li class="level" transition:appear>
            <button
              type="button"
              class="swatch"
              style:--level={colour(level)}
              aria-label="Level {level}: paint with it"
              aria-pressed={brush === level}
              disabled={locked}
              onclick={() => {
                chosen = level;
              }}
            ></button>
            <Stepper
              small
              typing
              label="Level {level}’s temperature"
              value={degreesNow}
              min={zone.min}
              max={zone.max}
              disabled={locked}
              onchange={(to: number) => {
                setLevel(level, to);
              }}
            />
            <button
              type="button"
              class="remove"
              aria-label="Remove level {level}: its half hours become Normal"
              disabled={locked}
              onclick={() => {
                removeLevel(level);
              }}
            >
              ×
            </button>
          </li>
        {/each}
        <li>
          <button type="button" class="button" disabled={locked || freeLevel(week) === null} onclick={addLevel}>
            Add a level
          </button>
        </li>
      </ul>
      {#if changes.length > 0}
        <ul class="changes" aria-label="Where each level was last changed">
          {#each changes as { level, value: degreesThen, words } (level)}
            <li transition:appear>
              <span
                class={['swatch', 'still', { normal: level === NORMAL }]}
                style:--level={colour(level)}
                aria-hidden="true"
              ></span>
              {level === NORMAL ? 'Normal' : degrees(degreesThen)}: changed {words}
            </li>
          {/each}
        </ul>
      {/if}

      <ul class="days">
        {#each days as day (day.day)}
          <li>
            <div class="row">
              <button
                type="button"
                class="name"
                aria-expanded={open === day.day}
                aria-label={words(day)}
                onclick={() => {
                  toggle(day.day);
                }}
              >
                <span class="long">{day.name}</span>
                <span class="short" aria-hidden="true">{day.name.slice(0, 2)}</span>
              </button>
              <!-- The bar repeats the day's button for the mouse and a finger; the button is the keyboard's. -->
              <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
              <div
                class={{ bar: true, open: open === day.day }}
                onclick={() => {
                  toggle(day.day);
                }}
                onpointerdown={(event) => {
                  down(event, day.day);
                }}
                onpointermove={move}
                onpointerup={up}
                onpointercancel={() => {
                  drag = null;
                }}
              >
                {#each day.periods as period (period.key)}
                  <span
                    class="period"
                    style:left={left(period.from)}
                    style:width={left(period.to - period.from)}
                    style:--level={colour(period.level)}
                    transition:appear
                  >
                    <span class="figures">{degrees(valueOf(period.level))}</span>
                  </span>
                {/each}
                {#if drag?.day === day.day}
                  <span
                    class="period dragging"
                    style:left={left(Math.min(drag.a, drag.b))}
                    style:width={left(Math.abs(drag.a - drag.b) + 1)}
                  ></span>
                {/if}
              </div>
            </div>

            {#if open === day.day}
              <div class="editor" transition:fold>
                {#each day.periods as period (period.key)}
                  <div class="line" transition:fold>
                    <span class="times">
                      <select
                        aria-label="From"
                        disabled={locked}
                        value={period.from}
                        onchange={(event) => {
                          const from = value(event);
                          change(day.day, period, { ...period, from, to: Math.max(period.to, from + 1) });
                        }}
                      >
                        {#each STARTS as cell (cell)}
                          <option value={cell}>{clockOf(cell)}</option>
                        {/each}
                      </select>
                      <span aria-hidden="true">–</span>
                      <select
                        aria-label="To"
                        disabled={locked}
                        value={period.to}
                        onchange={(event) => {
                          change(day.day, period, { ...period, to: value(event) });
                        }}
                      >
                        {#each STARTS as cell (cell)}
                          {#if cell >= period.from}
                            <option value={cell + 1}>{clockOf(cell + 1)}</option>
                          {/if}
                        {/each}
                      </select>
                    </span>
                    <span class="on">
                      <span class="swatch still" style:--level={colour(period.level)} aria-hidden="true"></span>
                      <select
                        aria-label="Level"
                        disabled={locked}
                        value={period.level}
                        onchange={(event) => {
                          change(day.day, period, { ...period, level: value(event) });
                        }}
                      >
                        {#each levels as { level, value: degreesNow } (level)}
                          <option value={level}>{level} · {degrees(degreesNow)}</option>
                        {/each}
                      </select>
                    </span>
                    <button
                      type="button"
                      class="remove"
                      aria-label="Remove this period"
                      disabled={locked}
                      onclick={() => {
                        remove(day.day, period);
                      }}
                    >
                      ×
                    </button>
                  </div>
                {:else}
                  <p class="hint" transition:fold>Normal all day.</p>
                {/each}
                <div class="tools">
                  <button
                    type="button"
                    class="button"
                    disabled={locked || !roomFor(week, day.day)}
                    onclick={() => {
                      add(day.day);
                    }}
                  >
                    Add a period
                  </button>
                  <span class="copy" role="group" aria-label="Copy {day.name} to">
                    <span class="hint">Copy to</span>
                    {#each days as other (other.day)}
                      {#if other.day !== day.day}
                        <button
                          type="button"
                          class="button chip"
                          aria-label={other.name}
                          aria-pressed={alike(day.day, other.day)}
                          disabled={locked}
                          onclick={() => {
                            copy(day.day, [other.day]);
                          }}
                        >
                          {other.name.slice(0, 2)}
                        </button>
                      {/if}
                    {/each}
                    <button
                      type="button"
                      class="button"
                      disabled={locked}
                      onclick={() => {
                        copy(
                          day.day,
                          Array.from({ length: DAYS }, (_, d) => d),
                        );
                      }}
                    >
                      All
                    </button>
                  </span>
                </div>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
      <div class="row axis figures" aria-hidden="true">
        <span class="name"></span>
        <span class="hours">
          {#each HOURS as hour (hour)}
            <span style:left={left(hour * 2)}>{hour}</span>
          {/each}
        </span>
      </div>
      <p class="hint mouse">Choose a level and drag across a day to paint it; press a day to change it.</p>
    </div>
  {:else if $editor.error}
    <div class="part" transition:fold>
      <p class="failed" role="alert">{$editor.error}</p>
      <button
        type="button"
        class="button"
        disabled={!live}
        onclick={() => {
          editor.retry();
        }}
      >
        Try again
      </button>
    </div>
  {:else}
    <p class="hint" transition:fold>
      {#if live}<span class="spinner" aria-hidden="true"></span> Reading the week…{:else}The week is read once the root
        answers again.{/if}
    </p>
  {/if}

  {#if $editor.draft}
    <DraftBar
      what="The week was"
      overtaken={$editor.overtaken}
      error={$editor.error}
      saving={$editor.busy === 'saving'}
      {locked}
      ondiscard={() => {
        editor.discard();
      }}
      onsave={() => editor.save()}
    />
  {/if}
</section>

<style>
  .week {
    --name: 92px;
  }
  .top {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }
  .levels {
    margin: 14px 0 0;
    padding: 0;
    list-style: none;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 18px;
  }
  .level {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .about {
    font-size: 13.5px;
    color: var(--muted);
  }
  .changes {
    margin: 10px 0 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-wrap: wrap;
    gap: 4px 18px;
    font-size: 13px;
    color: var(--muted);
  }
  .changes li {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .changes .swatch {
    width: 10px;
    height: 10px;
    border-radius: 3px;
  }
  .swatch {
    width: 22px;
    height: 22px;
    padding: 0;
    flex: none;
    background: color-mix(in srgb, var(--level) 60%, var(--surface));
    border: 1px solid color-mix(in srgb, var(--level) 70%, var(--text));
    border-radius: 6px;
    cursor: pointer;
  }
  .swatch.normal {
    background: var(--surface-2);
    border-color: var(--faint);
  }
  .swatch[aria-pressed='true'] {
    outline: 2px solid var(--text);
    outline-offset: 2px;
  }
  .swatch.still {
    width: 14px;
    height: 14px;
    border-radius: 4px;
    cursor: default;
  }
  .on {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .days {
    margin: 16px 0 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .row {
    display: grid;
    grid-template-columns: var(--name) minmax(0, 1fr);
    align-items: center;
    gap: 10px;
  }
  .name {
    padding: 4px 0;
    text-align: left;
    font-size: 13.5px;
    font-weight: 550;
    color: var(--text);
    background: none;
    border: 0;
    cursor: pointer;
  }
  .short {
    display: none;
  }
  .bar {
    position: relative;
    height: 30px;
    overflow: hidden;
    background: repeating-linear-gradient(to right, var(--line) 0 1px, transparent 1px 25%), var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 8px;
    cursor: pointer;
    user-select: none;
    transition: border-color var(--quick) var(--ease);
  }
  .bar:hover,
  .bar.open {
    border-color: var(--faint);
  }
  .period {
    position: absolute;
    top: 0;
    bottom: 0;
    display: grid;
    place-items: center;
    overflow: hidden;
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
    background: color-mix(in srgb, var(--level, var(--faint)) 42%, var(--surface));
    box-shadow: inset 0 0 0 1px var(--surface);
    border-radius: 6px;
    pointer-events: none;
    container-type: inline-size;
    transition:
      left var(--move) var(--ease),
      width var(--move) var(--ease),
      background var(--move) var(--ease);
  }
  /* A period too short for its temperature shows its colour alone. */
  @container (width < 36px) {
    .period .figures {
      display: none;
    }
  }
  .period.dragging {
    background: color-mix(in srgb, var(--text) 16%, transparent);
    transition: none;
  }
  .editor {
    margin: 6px 0 8px var(--name);
    padding: 12px 14px 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-small);
  }
  .line {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px 14px;
  }
  .times {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-right: auto;
  }
  select {
    padding: 6px 8px;
    font: inherit;
    font-variant-numeric: tabular-nums;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 8px;
  }
  .remove {
    width: 32px;
    height: 32px;
    font-size: 18px;
    line-height: 1;
    color: var(--muted);
    background: none;
    border: 1px solid transparent;
    border-radius: 50%;
    cursor: pointer;
  }
  .remove:hover:not(:disabled) {
    color: var(--bad);
    border-color: var(--line);
  }
  .tools {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 16px;
  }
  .copy {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px;
    margin-left: auto;
  }
  .copy .hint {
    margin: 0 4px 0 0;
  }
  .chip {
    padding: 6px 9px;
  }
  .chip[aria-pressed='true'] {
    color: var(--muted);
    background: var(--surface-2);
  }
  button:disabled,
  select:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .axis {
    margin-top: 4px;
    font-size: 11.5px;
    color: var(--faint);
  }
  .hours {
    position: relative;
    height: 16px;
  }
  .hours span {
    position: absolute;
    transform: translateX(-50%);
  }
  .hours span:first-child {
    transform: none;
  }
  .hours span:last-child {
    transform: translateX(-100%);
  }
  .mouse {
    display: none;
    margin-top: 8px;
  }
  @media (hover: hover) and (pointer: fine) {
    .mouse {
      display: block;
    }
  }
  .failed {
    margin: 0;
    font-size: 13.5px;
    color: var(--bad);
  }
  @media (width < 560px) {
    .week {
      --name: 26px;
    }
    .long {
      display: none;
    }
    .short {
      display: inline;
    }
    .editor {
      margin-left: 0;
    }
    .copy {
      margin-left: 0;
    }
  }
</style>
