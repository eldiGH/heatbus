<!-- One room's page: its temperature as it moves and since the page opened, what it heats to and why, its air as
     its unit reads it, each with when it last changed (`lib/fresh.ts`), and its control (`lib/control.ts`): what it heats to now, a hold, its
     normal temperature in a line under that wherever it is another (`lib/lines.ts`), its mode; under them its week (`Week.svelte`) and its
     settings (`RoomSettings.svelte`), its room unit and its loops (`Place.svelte`), and its removal (`RemoveRoom.svelte`).
     A room on a duty cycle has no temperature: its share of the time stands there, and what is about a temperature is left out. -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import { zoneTrouble } from '../lib/attention.ts';
  import { dial, leftWords, openWords } from '../lib/cycle.ts';
  import { Act, type Command, type Outcome, SHARE_STEP, Wish, after, outcomeWords, wishSign } from '../lib/control.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import {
    NONE,
    degrees,
    dutyWords,
    hectopascals,
    heating as heats,
    switchWords,
    onDuty,
    percent,
    sourceWords,
    whole,
    zoneName,
  } from '../lib/format.ts';
  import { type Marks, ageWords, measuredWords } from '../lib/fresh.ts';
  import { HOLDS, until, untilWords } from '../lib/hold.ts';
  import { Before, lines } from '../lib/lines.ts';
  import type { Device, Zone } from '../lib/messages.ts';
  import { href, itemOf } from '../lib/route.ts';
  import { spark } from '../lib/spark.ts';
  import { clock, span } from '../lib/time.ts';
  import { HISTORY_MS, type House, type Sample } from '../lib/tree.ts';
  import { handState, handWords } from '../lib/manifold.ts';
  import { placeSettings } from '../lib/place.ts';
  import Dial from './Dial.svelte';
  import Place from './Place.svelte';
  import RemoveRoom from './RemoveRoom.svelte';
  import RoomSettings from './RoomSettings.svelte';
  import Said from './Said.svelte';
  import Slider from './Slider.svelte';
  import Stepper from './Stepper.svelte';
  import Temperature from './Temperature.svelte';
  import Week from './Week.svelte';
  import { appear, carried, fold } from './moves.ts';

  let {
    zone,
    unit,
    house,
    history,
    marks,
    unitMarks,
    now,
    rootTime,
    live,
    ask,
    drafts,
  }: {
    zone: Zone | undefined;
    unit: Device | undefined;
    house: House;
    history: readonly Sample[];
    /** When the zone's readings, and its unit's, last changed. */
    marks: Marks | undefined;
    unitMarks: Marks | undefined;
    now: number;
    /** The time by the root's clock; `null` while it is not known. */
    rootTime: number | null;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  /** Ask for this room's `command`, made from its zone's number. */
  function asks(command: (zone: number) => Command): Promise<Outcome> {
    return zone ? ask(command(zone.zone)) : Promise.resolve({ kind: 'lost' });
  }

  // What is being changed by hand: shown at once, sent once the hand rests, kept until the feed shows it.
  const setpoint = new Wish<number>({ after, send: (value) => asks((zone) => ({ type: 'setpoint', zone, value })) });
  const normal = new Wish<number>({ after, send: (value) => asks((zone) => ({ type: 'normal', zone, value })) });
  const mode = new Wish<Zone['mode']>({ after, send: (mode) => asks((zone) => ({ type: 'mode', zone, mode })) }, 0);
  const share = new Wish<number>({ after, send: (share) => asks((zone) => placeSettings(zone, { share })) });
  $effect(() => {
    setpoint.actual(zone?.setpoint ?? null);
    normal.actual(zone?.normal ?? null);
    mode.actual(zone?.mode ?? null);
    share.actual(zone?.share ?? null);
  });
  // Leaving the page within a press's rest still sends it.
  onDestroy(() => {
    setpoint.flush();
    normal.flush();
    mode.flush();
    share.flush();
    holding.drop();
  });

  /** What the room is set to heat to: as asked for, else as its unit applies it. */
  let set = $derived($setpoint.wanted ?? zone?.setpoint ?? zone?.normal ?? null);
  /** The temperature under the hand while the slider is dragged: shown, and set only as the hand lets go. */
  let dragged = $state<number | null>(null);
  /** What the control says of its temperatures: the large one, and the lines under it. */
  let said = $derived(zone ? lines(zone, rootTime ?? now) : null);
  /** The large value's stepper, which a line's value comes from and goes back to (`carried`). */
  let large = $state<HTMLElement>();
  /** What the normal temperature was before the large buttons changed it a moment ago: a hold then puts it back. */
  const before = new Before();
  /** The large buttons or the slider chose `value`. */
  function heatTo(value: number) {
    if (zone && said?.main === 'normal') before.changed(zone.normal, Date.now());
    notBack = null;
    setpoint.set(value);
  }

  /** A hold being started, by its minutes, or ended, 0, until the room shows it. */
  const holding = new Act<number>(after);
  $effect(() => {
    if (zone) holding.told();
  });
  async function endHold() {
    await holding.do(
      0,
      () => asks((zone) => ({ type: 'end_hold', zone })),
      () => (zone?.hold ? 'no' : 'yes'),
    );
  }
  /**
   * Hold the temperature shown for `minutes`. The hold carries it, so a press still resting is not sent behind it;
   * and where that temperature was set for good only a moment ago, it was meant for the hold: the normal
   * temperature is put back as it was.
   */
  async function holdFor(minutes: number) {
    if (set === null) return;
    const value = set;
    const back = said?.main === 'normal' ? before.back(value, Date.now()) : null;
    notBack = null;
    // At the temperature the room has, the feed has nothing to show of it.
    const changed = $setpoint.wanted !== null || value !== zone?.setpoint;
    if (changed) setpoint.asked(value);
    const end = zone?.hold?.until;
    const taken = await holding.do(
      minutes,
      () => asks((zone) => ({ type: 'hold', zone, value, minutes })),
      () => (zone?.hold ? (zone.hold.until === end ? 'maybe' : 'yes') : 'no'),
    );
    if (!taken && changed) setpoint.drop();
    if (!taken) return;
    before.forget();
    if (back === null) return;
    // Not as a wish of its own, which goes by the feed and may not have seen the change this undoes. Where the feed
    // has it at that temperature, the change never got there or is yet to be told: there is nothing to wait for.
    const waits = zone?.normal !== back;
    if (waits) normal.asked(back);
    const outcome = await asks((zone) => ({ type: 'normal', zone, value: back }));
    if (outcome.kind === 'done') return;
    if (waits) normal.drop();
    notBack = `The temperature after the hold was not put back to ${degrees(back)}. ${outcomeWords(outcome)}`;
  }
  /** Why the normal temperature was not put back after a hold took its change, until the next press. */
  let notBack = $state<string | null>(null);
  let failed = $derived($setpoint.error ?? $holding.error ?? notBack ?? (zone?.unit ? $normal.error : null));

  /** Whether the hour a hold ends at is being chosen, and that hour and its day as their fields have them. */
  let choosing = $state(false);
  let hour = $state('');
  /** Empty for the next time the clock shows the hour. */
  let day = $state('');
  /** The hold until that hour, by the root's clock where it is known: the root counts it from when it is asked. */
  let untilHour = $derived(until(hour, day, rootTime ?? now));
  /** Whether the hold being started was asked by its hour, and not by one of the lengths: which button waits. */
  let byHour = $state(false);
  async function holdUntil() {
    if (untilHour?.kind !== 'ok') return;
    choosing = false;
    byHour = true;
    await holdFor(untilHour.minutes);
  }

  const W = 600;
  const H = 150;

  let graph = $derived(zone ? spark(history, now, HISTORY_MS, W, H, zone.target) : null);
  /** Where the pointer is on the graph, 0 at its left edge to 1; `null` while it is not on it. */
  let pointed = $state<number | null>(null);
  let read = $derived(pointed === null ? null : (graph?.read(pointed) ?? null));
  const seconds = new Intl.DateTimeFormat(undefined, { timeStyle: 'medium' });

  function point(event: PointerEvent & { currentTarget: HTMLElement }) {
    const { left, width } = event.currentTarget.getBoundingClientRect();
    pointed = Math.min(1, Math.max(0, (event.clientX - left) / width));
  }

  let duty = $derived(zone !== undefined && onDuty(zone));
  let turn = $derived(zone?.switchAt ?? null);
  let trouble = $derived(zone ? zoneTrouble(zone) : null);
  /** What its tile among the rooms shares with this page. */
  let item = $derived(zone && itemOf({ view: 'room', zone: zone.zone }));
  /** Whether all its loops are opened (`true`) or closed by hand, whatever it needs (`lib/manifold.ts`). */
  let hand = $derived(zone ? handState(house, zone) : null);
  let byHand = $derived(zone ? handWords(house, zone) : null);
  let heating = $derived(hand ?? (zone !== undefined && heats(zone)));
  /** When time alone switches its loops, where its temperature does not. */
  let switches = $derived(zone === undefined ? null : switchWords(zone, rootTime));
  let stateWords = $derived(
    hand === null ? (heating ? 'Heating' : 'Idle') : hand ? 'Opened by hand' : 'Closed by hand',
  );
  let since = $derived(history[0] ? Math.min(now - history[0].at, HISTORY_MS) : null);
  let low = $derived(history.length > 0 ? Math.min(...history.map((s) => s.value)) : null);
  let high = $derived(history.length > 0 ? Math.max(...history.map((s) => s.value)) : null);
  let measured = $derived(ageWords(marks?.current, now));
</script>

{#snippet reading(label: string, value: string, mark: Marks[string] | undefined)}
  <div>
    <dt>{label}</dt>
    <dd class="figures">{value}</dd>
    {#if ageWords(mark, now)}<dd class="age">{ageWords(mark, now)}</dd>{/if}
  </div>
{/snippet}

<a class="back" href={href({ view: 'rooms' })}><span aria-hidden="true">‹</span> Rooms</a>

{#if zone}
  <div class="heading">
    <h1 class="page-title" data-shared="{item}/name">{zoneName(zone)}</h1>
    {#if !duty}
      <div class="mode" role="group" aria-label="Mode">
        {#each [['auto', 'Auto'], ['manual', 'Manual']] as const as [value, name] (value)}
          <button
            type="button"
            aria-pressed={($mode.wanted ?? zone.mode) === value}
            disabled={!live}
            onclick={() => {
              mode.set(value);
            }}
          >
            {#if $mode.wanted === value}
              <span class="spinner" aria-hidden="true"></span>
            {:else if $mode.came && zone.mode === value}
              <span class="came" aria-hidden="true" in:appear>✓</span>
            {/if}
            {name}
          </button>
        {/each}
      </div>
    {/if}
  </div>
  {#if $mode.error}
    <p class="failed" transition:fold role="alert">{$mode.error}</p>
  {/if}

  {#if trouble}
    <p class="trouble {trouble.severity}" role="status" transition:fold>{trouble.text}</p>
  {/if}

  {#if byHand}
    <p class="trouble note" role="status" transition:fold>{byHand}</p>
  {/if}

  {#if duty}
    <section class={{ card: true, now: true, heating }} data-shared="{item}/card">
      <div class="cycle">
        <div class="dial" data-shared="{item}/dial">
          <Dial {...dial(zone, rootTime)} {heating} />
          <div class="share figures"><span data-shared="{item}/temperature">{percent(zone.share)}</span></div>
        </div>
        <div>
          <div class={{ state: true, on: heating }}>
            <span class="pulse" aria-hidden="true"></span>
            {stateWords}
          </div>
          <!-- By hand, its loops do not follow the cycle: the line above says until when. -->
          {#if hand !== null}
            <div class="measured">{openWords(zone.share)}</div>
          {:else if turn === null || rootTime === null}
            <div class="turn">{dutyWords(zone, rootTime)}</div>
          {:else}
            <div class="turn figures">{zone.open ? 'Closes' : 'Opens'} at <strong>{clock(turn)}</strong></div>
            <div class="target figures">{leftWords(turn, rootTime)}</div>
            <div class="measured">{openWords(zone.share)}</div>
          {/if}
        </div>
      </div>
      <div class="control">
        <div class="set">
          <span class="what-set">
            <span class="label">Share of the time open</span>
            <Said plain sign={wishSign($share)} way="Setting…" there="Set" />
          </span>
          <Stepper
            label="Share of the time open"
            value={$share.wanted ?? zone.share}
            min={0}
            max={100}
            step={SHARE_STEP}
            words={percent}
            pending={$share.wanted !== null}
            disabled={!live}
            onchange={(value: number) => {
              share.set(value);
            }}
          />
        </div>
        {#if $share.error}
          <p class="failed" transition:fold role="alert">{$share.error}</p>
        {/if}
      </div>
    </section>
  {:else}
    <div class="columns">
      <section class={{ card: true, now: true, heating }} data-shared="{item}/card">
        <div class="reading">
          <div class="temp" data-shared="{item}/temperature"><Temperature value={zone.current} /></div>
          <div class="beside">
            <div class={{ state: true, on: heating }}>
              <span class="pulse" aria-hidden="true"></span>
              {stateWords}
            </div>
            <div class="target">
              {#if zone.target !== null}
                to <strong class="figures">{degrees(zone.target)}</strong>
                {sourceWords(zone.source) ?? ''}
              {:else}
                Normal temperature {degrees(zone.normal)}
              {/if}
            </div>
            {#if switches && hand === null}<div class="measured" transition:fold>{switches}</div>{/if}
            {#if measured}<div class="measured">Temperature {measured}</div>{/if}
          </div>
        </div>

        {#if zone.unit !== null && set !== null && said}
          <div class="control" transition:fold>
            <div class="set">
              <span class="what-set">
                <span class="label">{said.label}</span>
                {#if said.note}<span class="note figures">{said.note}</span>{/if}
                <Said plain sign={wishSign($setpoint)} way="Setting…" there="Set" />
              </span>
              <!-- Its value comes anew where it turns into another temperature, the normal one or not, as that one
                   goes to its line or comes from it; the buttons stay, with the focus they have. -->
              <div bind:this={large}>
                <Stepper
                  label="Temperature"
                  value={dragged ?? set}
                  min={zone.min}
                  max={zone.max}
                  pending={dragged !== null || $setpoint.wanted !== null}
                  disabled={!live}
                  typing
                  what={said.main === 'normal'}
                  onchange={heatTo}
                />
              </div>
            </div>
            <Slider
              label="Temperature"
              value={set}
              min={zone.min}
              max={zone.max}
              mark={zone.current}
              pending={$setpoint.wanted !== null}
              disabled={!live}
              onmove={(value: number | null) => {
                dragged = value;
              }}
              onchange={heatTo}
            />
            {#each said.under as line (line.kind)}
              <div
                class="under"
                in:carried={{ other: () => large, back: false }}
                out:carried={{ other: () => large, back: true }}
              >
                {#if line.kind === 'normal'}
                  <span class="what-set">
                    <span class="label">{line.label}</span>
                    <Said plain sign={wishSign($normal)} way="Setting…" there="Set" />
                  </span>
                  <Stepper
                    small
                    typing
                    label="Normal temperature"
                    value={$normal.wanted ?? zone.normal}
                    min={zone.min}
                    max={zone.max}
                    pending={$normal.wanted !== null}
                    disabled={!live}
                    onchange={(value: number) => {
                      before.forget();
                      normal.set(value);
                    }}
                  />
                {:else}
                  <span class="what-set"><span class="label">{line.label}</span></span>
                  {#if line.value !== null}<span class="then figures" data-value>{degrees(line.value)}</span>{/if}
                {/if}
              </div>
            {/each}
            <div class="hold">
              {#if zone.hold}
                <button type="button" disabled={!live || $holding.busy !== null} onclick={endHold}>
                  {#if $holding.busy === 0}<span class="spinner" aria-hidden="true"></span>{/if}
                  End hold
                </button>
              {/if}
              <span class="label">{zone.hold ? 'Or from now for' : 'Hold it for'}</span>
              <span class="lengths">
                {#each HOLDS as minutes (minutes)}
                  <button
                    type="button"
                    disabled={!live || $holding.busy !== null}
                    aria-label="Hold for {minutes / 60} hours"
                    onclick={() => {
                      byHour = false;
                      void holdFor(minutes);
                    }}
                  >
                    {#if $holding.busy === minutes && !byHour}<span class="spinner" aria-hidden="true"></span>{/if}
                    {minutes / 60} h
                  </button>
                {/each}
                <button
                  type="button"
                  aria-expanded={choosing}
                  disabled={!live || $holding.busy !== null}
                  onclick={() => {
                    choosing = !choosing;
                  }}
                >
                  {#if byHour && $holding.busy !== null && $holding.busy !== 0}
                    <span class="spinner" aria-hidden="true"></span>
                  {/if}
                  Until…
                </button>
              </span>
            </div>
            {#if choosing}
              <form
                class="until"
                transition:fold
                onsubmit={(event) => {
                  event.preventDefault();
                  void holdUntil();
                }}
              >
                <label>
                  <span class="label">Hold it until</span>
                  <input class="input figures" type="time" required bind:value={hour} />
                </label>
                <label>
                  <span class="label">on</span>
                  <input
                    class="input figures"
                    type="date"
                    aria-label="Day, where it is not the next"
                    bind:value={day}
                  />
                </label>
                <button
                  type="submit"
                  class="button primary"
                  disabled={!live || $holding.busy !== null || untilHour?.kind !== 'ok'}
                >
                  Hold
                </button>
                <span class={{ sub: true, far: untilHour !== null && untilHour.kind !== 'ok' }} role="status">
                  {untilWords(untilHour, rootTime ?? now)}
                </span>
              </form>
            {/if}
            {#if failed}
              <p class="failed" transition:fold role="alert">{failed}</p>
            {/if}
          </div>
        {/if}

        {#if graph && since !== null}
          <div class="graph figures" transition:fold>
            {#each graph.ticks as tick (tick.value)}
              <span class="tick" style:top="{(tick.y / H) * 100}%">{degrees(tick.value)}</span>
            {/each}
            <!-- Reading a point is for the eye; the caption says the range in words. -->
            <div
              class="plot"
              aria-hidden="true"
              onpointerdown={point}
              onpointermove={point}
              onpointerleave={() => (pointed = null)}
              onpointercancel={() => (pointed = null)}
            >
              <svg viewBox="0 0 {W} {H}" preserveAspectRatio="none">
                {#each graph.ticks as tick (tick.value)}
                  <line class="grid" x1="0" x2={W} y1={tick.y} y2={tick.y} />
                {/each}
                {#if graph.target !== null}
                  <line class="goal" x1="0" x2={W} y1={graph.target} y2={graph.target} />
                {/if}
                <path class="area" d={graph.area} />
                <path class="line" d={graph.line} />
              </svg>
              {#if pointed !== null && read}
                <span class="cursor" style:left="{pointed * 100}%"></span>
                <span class="point" style:left="{pointed * 100}%" style:top="{(read.y / H) * 100}%"></span>
                <span class="read" style:left="{pointed * 100}%" style:translate="{-pointed * 100}% 0">
                  <strong>{degrees(read.value)}</strong> at {seconds.format(read.at)}
                </span>
              {/if}
            </div>
          </div>
          <div class="caption figures">
            <span>The last {span(since)}, since this page opened</span>
            <span>{degrees(low)} to {degrees(high)}</span>
          </div>
        {/if}
      </section>

      <div class="side">
        <section class="card">
          <div class="label">Heating</div>
          <dl class="facts">
            <!-- A room with a unit has it in its control above; one without has no control but this. -->
            {#if zone.unit === null}
              <div class="wide" transition:fold>
                <dt>Normal temperature</dt>
                <dd>
                  <Stepper
                    small
                    typing
                    label="Normal temperature"
                    value={$normal.wanted ?? zone.normal}
                    min={zone.min}
                    max={zone.max}
                    pending={$normal.wanted !== null}
                    disabled={!live}
                    onchange={(value: number) => {
                      normal.set(value);
                    }}
                  />
                  <Said plain sign={wishSign($normal)} way="Setting…" there="Set" />
                  {#if $normal.error}
                    <p class="failed" transition:fold role="alert">{$normal.error}</p>
                  {/if}
                </dd>
              </div>
            {/if}
            <div class="wide">
              <dt>Share of time open</dt>
              <dd class="open figures">
                <span>{zone.unit === null ? NONE : whole(zone.duty * 100, '%')}</span>
                {#if zone.unit !== null}
                  <span class="bar" aria-hidden="true"><span style:width="{Math.round(zone.duty * 100)}%"></span></span>
                {/if}
              </dd>
            </div>
            {#if zone.next && !zone.hold}
              <div class="wide" transition:fold>
                <dt>Next change</dt>
                <dd>{degrees(zone.next.setpoint)} at {clock(zone.next.at)}</dd>
              </div>
            {/if}
            {#if zone.condensationFloor !== null}
              <div class="wide" transition:fold>
                <dt>Condensation guard</dt>
                <dd>not below {degrees(zone.condensationFloor)}</dd>
              </div>
            {/if}
          </dl>
        </section>

        <section class="card">
          <div class="label">Air</div>
          <dl class="facts">
            {@render reading('Humidity', whole(zone.humidity, '%'), marks?.humidity)}
            {@render reading('CO₂', whole(unit?.readings?.co2 ?? null, 'ppm'), unitMarks?.co2)}
            {@render reading('VOC index', whole(unit?.readings?.voc ?? null, ''), unitMarks?.voc)}
            {@render reading('NOx index', whole(unit?.readings?.nox ?? null, ''), unitMarks?.nox)}
            {@render reading('Pressure', hectopascals(unit?.readings?.pressure ?? null), unitMarks?.pressure)}
            {@render reading('Light', whole(unit?.readings?.lux ?? null, 'lx'), unitMarks?.lux)}
          </dl>
          {#if unit && zone.humidity !== null}<p class="sub measured">{measuredWords(unit.path)}</p>{/if}
        </section>
      </div>
    </div>

    <Week {zone} {live} {drafts} />
  {/if}
  <!-- What is set once: the room's own settings, and beside them which room unit it has and where its loops are. -->
  <div class="columns">
    <RoomSettings {zone} {live} {drafts} />
    <Place {zone} {unit} {house} {live} {rootTime} {ask} {drafts} />
  </div>
  <RemoveRoom {zone} {house} {live} {ask} />
{:else}
  <h1 class="page-title">No such room</h1>
  <p class="empty">This zone is not in use.</p>
{/if}

<style>
  .heading {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px 12px;
  }
  .mode {
    margin-top: 8px;
    display: flex;
    padding: 3px;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 999px;
  }
  .mode button {
    padding: 4px 14px;
    font-size: 13px;
    font-weight: 600;
    color: var(--muted);
    background: none;
    border: 0;
    border-radius: 999px;
    cursor: pointer;
    transition:
      background var(--move) var(--ease),
      color var(--move) var(--ease);
  }
  .mode button[aria-pressed='true'] {
    color: var(--text);
    background: var(--surface);
    box-shadow: var(--shadow);
  }
  .mode button:disabled,
  .hold button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .mode .spinner,
  .hold .spinner {
    width: 11px;
    height: 11px;
    vertical-align: -1px;
  }
  .came {
    color: var(--ok);
  }
  .what-set {
    min-height: 44px;
    display: flex;
    flex-direction: column;
    justify-content: center;
  }
  .failed {
    margin: 0;
    font-size: 13.5px;
    color: var(--bad);
  }
  .control {
    position: relative;
    margin-top: 20px;
    padding-top: 18px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    border-top: 1px solid var(--line);
  }
  .set,
  .hold {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 14px;
  }
  /* On a narrow screen the words break, and the buttons keep their place at the right. */
  .set,
  .under {
    justify-content: space-between;
    flex-wrap: nowrap;
  }
  .note {
    font-weight: 550;
  }
  .under {
    display: flex;
    align-items: center;
    gap: 4px 14px;
    color: var(--muted);
  }
  .under .what-set {
    min-height: 32px;
  }
  /* Under the value over it, which has a button to its right. */
  .then {
    margin-right: 38px;
    min-width: 3.2em;
    text-align: center;
    font-weight: 550;
    color: var(--text);
  }
  .until {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 12px;
  }
  .until label {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .until .sub {
    flex-basis: 100%;
  }
  .until .far {
    color: var(--wait);
  }
  .open {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .open span:first-child {
    min-width: 3em;
  }
  .bar {
    flex: 1;
    height: 6px;
    background: var(--line);
    border-radius: 999px;
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--warm);
    border-radius: 999px;
    transition: width var(--slow) var(--ease);
  }
  .lengths {
    display: flex;
    gap: 6px;
    margin-left: auto;
  }
  .hold button {
    padding: 6px 12px;
    font-size: 13.5px;
    font-weight: 550;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 999px;
    cursor: pointer;
    touch-action: manipulation;
  }
  .hold button:hover:not(:disabled) {
    border-color: var(--faint);
  }
  .trouble {
    margin: 0;
    padding: 10px 14px;
    color: var(--wait);
    background: color-mix(in srgb, var(--wait) 10%, transparent);
    border-radius: var(--radius-small);
  }
  .trouble.bad {
    color: var(--bad);
    background: color-mix(in srgb, var(--bad) 10%, transparent);
  }
  .trouble.note {
    color: var(--muted);
    background: var(--surface-2);
  }
  .columns {
    display: grid;
    grid-template-columns: minmax(0, 3fr) minmax(0, 2fr);
    gap: 18px;
  }
  @media (width < 820px) {
    .columns {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: 18px;
  }
  /* As high as what is beside it: its graph takes what room that leaves. */
  .now {
    position: relative;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    transition: border-color var(--slow) var(--ease);
  }
  .now::before {
    content: '';
    position: absolute;
    inset: 0;
    background: radial-gradient(120% 70% at 50% -20%, color-mix(in srgb, var(--warm) 14%, transparent), transparent);
    opacity: 0;
    transition: opacity var(--slow) var(--ease);
    pointer-events: none;
  }
  .now.heating::before {
    opacity: 1;
  }
  .now.heating {
    border-color: color-mix(in srgb, var(--warm) 30%, var(--line));
  }
  .cycle {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 14px 28px;
  }
  .dial {
    position: relative;
    width: 164px;
    height: 164px;
  }
  .share {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    font-size: 38px;
    font-weight: 300;
    letter-spacing: -0.03em;
  }
  .turn {
    margin-top: 6px;
    font-size: 22px;
    font-weight: 350;
  }
  .turn strong {
    font-weight: 600;
  }
  .reading {
    display: flex;
    align-items: flex-end;
    flex-wrap: wrap;
    gap: 6px 22px;
  }
  .temp {
    font-size: clamp(56px, 12vw, 76px);
    font-weight: 300;
    letter-spacing: -0.035em;
    line-height: 1;
  }
  .beside {
    padding-bottom: 8px;
  }
  .state {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 600;
    color: var(--muted);
    transition: color var(--slow) var(--ease);
  }
  .state.on {
    color: var(--warm);
  }
  .pulse {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--faint);
    transition: background var(--slow) var(--ease);
  }
  .on .pulse {
    background: var(--warm);
    animation: pulse 2.4s var(--ease) infinite;
  }
  @keyframes pulse {
    0% {
      box-shadow: 0 0 0 0 color-mix(in srgb, var(--warm) 55%, transparent);
    }
    70%,
    100% {
      box-shadow: 0 0 0 9px transparent;
    }
  }
  .target {
    color: var(--muted);
  }
  .measured {
    margin-top: 2px;
    font-size: 12.5px;
    color: var(--muted);
  }
  .card > .measured {
    margin-top: 14px;
  }
  .target strong {
    color: var(--text);
    font-weight: 600;
  }
  .graph {
    position: relative;
    flex: 1 0 150px;
    margin-top: 34px;
    padding-left: 44px;
  }
  .tick {
    position: absolute;
    left: 0;
    translate: 0 -50%;
    font-size: 12px;
    color: var(--muted);
  }
  /* A finger along it reads it; up and down still scrolls the page. */
  .plot {
    position: relative;
    height: 100%;
    touch-action: pan-y;
    cursor: crosshair;
  }
  .plot svg {
    display: block;
    width: 100%;
    height: 100%;
    overflow: visible;
  }
  .grid {
    stroke: var(--line);
    stroke-width: 1;
    vector-effect: non-scaling-stroke;
  }
  .cursor,
  .point,
  .read {
    position: absolute;
    pointer-events: none;
  }
  .cursor {
    inset-block: 0;
    width: 1px;
    background: var(--faint);
  }
  .point {
    width: 9px;
    height: 9px;
    translate: -50% -50%;
    background: var(--warm);
    border: 2px solid var(--surface);
    border-radius: 50%;
  }
  .read {
    bottom: calc(100% + 2px);
    padding: 1px 8px;
    font-size: 12.5px;
    white-space: nowrap;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 6px;
  }
  .line {
    fill: none;
    stroke: var(--warm);
    stroke-width: 2;
    stroke-linejoin: round;
    vector-effect: non-scaling-stroke;
  }
  .area {
    fill: color-mix(in srgb, var(--warm) 10%, transparent);
  }
  .goal {
    stroke: var(--faint);
    stroke-width: 1;
    stroke-dasharray: 3 4;
    vector-effect: non-scaling-stroke;
  }
  .caption {
    margin-top: 10px;
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 2px 12px;
    font-size: 12.5px;
    color: var(--muted);
  }
  .wide {
    grid-column: 1 / -1;
  }
</style>
