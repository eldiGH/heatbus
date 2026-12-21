<!-- A room's week (`lib/week.ts`): each day a bar of its 24 hours, blank where the room keeps its normal temperature
     and coloured where a period sets another. A day opens to its periods, each with its times and temperature, and
     can be copied to other days; with a mouse, dragging across a day's bar adds a period. Changes are a draft
     until saved, and the whole week is then sent at once. -->
<script lang="ts">
  import { fade, slide } from 'svelte/transition';

  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { degrees } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import {
    DAYS,
    DAY_CELLS,
    DAY_NAMES,
    type Period,
    WeekEditor,
    clockOf,
    copied,
    moved,
    newValue,
    painted,
    periods,
    roomFor,
  } from '../lib/week.ts';
  import Stepper from './Stepper.svelte';

  let {
    zone,
    live,
    ask,
  }: {
    zone: Zone;
    /** Whether the feed is open: nothing can be read or saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const editor = new WeekEditor({
    after,
    read: () => ask({ type: 'read_week', zone: zone.zone }),
    write: (cells) => ask({ type: 'week', zone: zone.zone, cells }),
  });
  $effect(() => {
    editor.feed(zone.week, live);
  });

  /** The week shown: as edited, else as the root holds it. */
  let week = $derived($editor.draft ?? $editor.saved);
  let days = $derived(week ? DAY_NAMES.map((name, day) => ({ name, day, periods: periods(week, day) })) : []);
  let locked = $derived(!live || $editor.busy === 'saving');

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
    editor.edit(painted(week, ended.day, from, to, newValue(week, zone.normal, zone.min, zone.max)));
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
    if (week) editor.edit(painted(week, day, period.from, period.to, null));
  }

  function add(day: number) {
    const room = week && roomFor(week, day);
    if (week && room) {
      editor.edit(painted(week, day, room.from, room.to, newValue(week, zone.normal, zone.min, zone.max)));
    }
  }

  function copy(day: number, to: readonly number[]) {
    if (week) editor.edit(copied(week, day, to));
  }

  /** Whether `other` holds what `day` does. */
  function alike(day: number, other: number): boolean {
    const [a, b] = [days[day]?.periods, days[other]?.periods];
    return JSON.stringify(a) === JSON.stringify(b);
  }

  /** Where a period lies along its day's bar, in percent. */
  function left(cell: number): string {
    return `${(cell / DAY_CELLS) * 100}%`;
  }

  /** How a period is coloured: cooler or warmer than the room's normal temperature, the stronger the further. */
  function tone(value: number): { kind: 'cool' | 'warm' | 'same'; strength: string } {
    const away = value - zone.normal;
    const kind = away < 0 ? 'cool' : away > 0 ? 'warm' : 'same';
    return { kind, strength: `${Math.min(70, 28 + Math.abs(away) * 9)}%` };
  }

  /** A day in words, for a screen reader. */
  function words(day: (typeof days)[number]): string {
    if (day.periods.length === 0) return `${day.name}: the normal temperature all day`;
    const said = day.periods.map((p) => `${degrees(p.value)} from ${clockOf(p.from)} to ${clockOf(p.to)}`);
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
        Blank is the normal temperature, {degrees(zone.normal)}.
        {#if zone.mode === 'manual'}
          In Manual the week waits: the room keeps its normal temperature.
        {/if}
      </p>
    </div>
    {#if $editor.justSaved}
      <span class="saved" role="status" transition:fade={{ duration: 200 }}>Saved</span>
    {/if}
  </div>

  {#if week}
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
              {#each day.periods as period (period.from)}
                <span
                  class="period {tone(period.value).kind}"
                  style:left={left(period.from)}
                  style:width={left(period.to - period.from)}
                  style:--strength={tone(period.value).strength}
                >
                  <span class="figures">{degrees(period.value)}</span>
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
            <div class="editor" transition:slide={{ duration: 200 }}>
              {#each day.periods as period (period.from)}
                <div class="line">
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
                  <Stepper
                    small
                    label="Temperature"
                    value={period.value}
                    min={zone.min}
                    max={zone.max}
                    disabled={locked}
                    onchange={(to: number) => {
                      change(day.day, period, { ...period, value: to });
                    }}
                  />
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
                <p class="hint">The normal temperature all day.</p>
              {/each}
              <div class="tools">
                <button
                  type="button"
                  class="pill"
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
                        class="pill chip"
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
                    class="pill"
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
    <p class="hint mouse">Drag across a day to add a period; press a day to change it.</p>
  {:else if $editor.error}
    <p class="failed" role="alert">{$editor.error}</p>
    <button
      type="button"
      class="pill"
      disabled={!live}
      onclick={() => {
        editor.retry();
      }}
    >
      Try again
    </button>
  {:else}
    <p class="hint">{live ? 'Reading the week…' : 'The week is read once the root answers again.'}</p>
  {/if}

  {#if $editor.draft}
    <div class="save" transition:slide={{ duration: 200 }}>
      <div class="said">
        <strong>Not saved yet.</strong>
        {#if $editor.overtaken}
          <span class="warn">The week was changed elsewhere meanwhile: saving replaces that.</span>
        {/if}
        {#if $editor.error}
          <span class="failed" role="alert">{$editor.error}</span>
        {/if}
      </div>
      <button
        type="button"
        class="pill"
        disabled={$editor.busy === 'saving'}
        onclick={() => {
          editor.discard();
        }}
      >
        Discard
      </button>
      <button type="button" class="pill primary" disabled={locked} onclick={() => editor.save()}>
        {$editor.busy === 'saving' ? 'Saving…' : 'Save'}
      </button>
    </div>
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
  .hint {
    margin: 2px 0 0;
    font-size: 13px;
    color: var(--muted);
  }
  .saved {
    padding: 3px 12px;
    font-size: 13px;
    font-weight: 600;
    color: var(--ok);
    background: color-mix(in srgb, var(--ok) 12%, transparent);
    border-radius: 999px;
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
    transition: border-color 0.2s;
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
    background: color-mix(in srgb, var(--faint) var(--strength, 30%), var(--surface));
    box-shadow: inset 0 0 0 1px var(--surface);
    border-radius: 6px;
    pointer-events: none;
    container-type: inline-size;
    transition:
      left 0.25s var(--ease),
      width 0.25s var(--ease),
      background 0.25s;
  }
  /* A period too short for its temperature shows its colour alone. */
  @container (width < 36px) {
    .period .figures {
      display: none;
    }
  }
  .period.cool {
    background: color-mix(in srgb, var(--cool) var(--strength), var(--surface));
  }
  .period.warm {
    background: color-mix(in srgb, var(--warm) var(--strength), var(--surface));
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
  .pill {
    padding: 6px 12px;
    font-size: 13.5px;
    font-weight: 550;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 999px;
    cursor: pointer;
    touch-action: manipulation;
  }
  .pill:hover:not(:disabled) {
    border-color: var(--faint);
  }
  .chip {
    padding: 6px 9px;
  }
  .chip[aria-pressed='true'] {
    color: var(--muted);
    background: var(--surface-2);
  }
  .primary {
    color: #fff;
    background: var(--warm);
    border-color: transparent;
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
  .save {
    margin-top: 16px;
    padding-top: 14px;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    border-top: 1px solid var(--line);
  }
  .said {
    margin-right: auto;
    display: flex;
    flex-direction: column;
    font-size: 13.5px;
  }
  .warn {
    color: var(--wait);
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
