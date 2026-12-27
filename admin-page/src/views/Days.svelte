<!-- The days of a week of levels (`lib/week.ts`), a room's or one that rooms share: each a bar of its 24 hours, blank
     where Normal applies and in a level's colour where that level does. With a mouse, dragging across a day's bar
     paints it. A day opens to its periods, each with its times and its level, and can be copied to other days. Where
     `still`, the days are only shown. -->
<script lang="ts" generics="S extends Shape">
  import {
    DAYS,
    DAY_CELLS,
    DAY_NAMES,
    type KeyedPeriod,
    NORMAL,
    type Period,
    type Shape,
    clockOf,
    copied,
    keyed,
    levelColour,
    moved,
    painted,
    periods,
    roomFor,
  } from '../lib/week.ts';
  import { appear, fold } from './moves.ts';

  let {
    week,
    levels,
    words,
    label,
    normal,
    locked,
    still = false,
    onedit,
    onpaint,
  }: {
    week: S;
    /** The levels beside Normal that a period can be on. */
    levels: readonly number[];
    /** How a level reads on its period: its temperature, or its number. */
    words: (level: number) => string;
    /** How it reads in the list of levels, and to a screen reader. */
    label: (level: number) => string;
    /** What applies in a day with no period, as in "Normal all day". */
    normal: string;
    /** Whether nothing can be changed now. */
    locked: boolean;
    still?: boolean;
    /** The week was changed to `week`. */
    onedit?: (week: S) => void;
    /** `day`'s cells from `from` up to `to` are to go on the level chosen; on another than Normal where they are a
     * `period` added. */
    onpaint?: (day: number, from: number, to: number, period: boolean) => void;
  } = $props();

  /** The periods last shown, by day, for each to keep its key (`keyed`). */
  let last: KeyedPeriod[][] = [];
  let days = $derived.by(() => {
    last = DAY_NAMES.map((_, day) => keyed(last[day] ?? [], periods(week, day)));
    return last.map((periods, day) => ({ name: DAY_NAMES[day] ?? '', day, periods }));
  });

  /** The day whose periods are open. */
  let open = $state<number | null>(null);
  /** A stretch being dragged over a day's bar with the mouse, its two ends as cells. */
  let drag = $state<{ day: number; a: number; b: number } | null>(null);
  /** A drag just ended on a bar: the click that follows it opens nothing. */
  let dragged = false;

  const HOURS = [0, 6, 12, 18, 24];
  /** The cells a period may start at, and end at. */
  const STARTS = Array.from({ length: DAY_CELLS }, (_, cell) => cell);

  /** The cell of a day's bar under the pointer. */
  function cellAt(event: PointerEvent): number {
    const bar = event.currentTarget as HTMLElement;
    const box = bar.getBoundingClientRect();
    const cell = Math.floor(((event.clientX - box.left) / box.width) * DAY_CELLS);
    return Math.min(DAY_CELLS - 1, Math.max(0, cell));
  }

  function down(event: PointerEvent, day: number) {
    if (event.pointerType !== 'mouse' || event.button !== 0 || locked || still) return;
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
    if (!ended || ended.a === ended.b) return;
    // The click comes at once, if at all: released off the bar, none does.
    dragged = true;
    setTimeout(() => {
      dragged = false;
    });
    onpaint?.(ended.day, Math.min(ended.a, ended.b), Math.max(ended.a, ended.b) + 1, false);
    open = ended.day;
  }

  function toggle(day: number) {
    if (still) return;
    if (dragged) {
      dragged = false;
      return;
    }
    open = open === day ? null : day;
  }

  function change(day: number, was: Period, now: Period) {
    onedit?.(moved(week, day, was, now));
  }

  function remove(day: number, period: Period) {
    onedit?.(painted(week, day, period.from, period.to, NORMAL));
  }

  function add(day: number) {
    const room = roomFor(week, day);
    if (room) onpaint?.(day, room.from, room.to, true);
  }

  function copy(day: number, to: readonly number[]) {
    onedit?.(copied(week, day, to));
  }

  /** Whether `other` holds what `day` does. */
  function alike(day: number, other: number): boolean {
    return JSON.stringify(periods(week, day)) === JSON.stringify(periods(week, other));
  }

  /** Where a period lies along its day's bar, in percent. */
  function left(cell: number): string {
    return `${(cell / DAY_CELLS) * 100}%`;
  }

  /** A day in words, for a screen reader. */
  function said(day: (typeof days)[number]): string {
    if (day.periods.length === 0) return `${day.name}: ${normal} all day`;
    const said = day.periods.map((p) => `${label(p.level)} from ${clockOf(p.from)} to ${clockOf(p.to)}`);
    return `${day.name}: ${said.join(', ')}`;
  }

  function value(event: Event): number {
    return Number((event.currentTarget as HTMLSelectElement).value);
  }
</script>

{#snippet name(day: string)}
  <span class="long">{day}</span>
  <span class="short" aria-hidden="true">{day.slice(0, 2)}</span>
{/snippet}

<div class="week">
  <ul class="days">
    {#each days as day (day.day)}
      <li>
        <div class="row">
          {#if still}
            <span class="name" role="img" aria-label={said(day)}>{@render name(day.name)}</span>
          {:else}
            <button
              type="button"
              class="name"
              aria-expanded={open === day.day}
              aria-label={said(day)}
              onclick={() => {
                toggle(day.day);
              }}
            >
              {@render name(day.name)}
            </button>
          {/if}
          <!-- The bar repeats the day's button for the mouse and a finger; the button is the keyboard's. -->
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div
            class={{ bar: true, still, open: open === day.day }}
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
                style:--level={levelColour(period.level)}
                transition:appear
              >
                <span class="figures">{words(period.level)}</span>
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
                  <span class="swatch still" style:--level={levelColour(period.level)} aria-hidden="true"></span>
                  <select
                    aria-label="Level"
                    disabled={locked}
                    value={period.level}
                    onchange={(event) => {
                      change(day.day, period, { ...period, level: value(event) });
                    }}
                  >
                    {#each levels as level (level)}
                      <option value={level}>{label(level)}</option>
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
              <p class="hint" transition:fold>{normal} all day.</p>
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
</div>

<style>
  .week {
    --name: 92px;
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
  .bar.still {
    cursor: default;
  }
  .bar.still:hover {
    border-color: var(--line);
  }
  span.name {
    cursor: default;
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
