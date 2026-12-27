<!-- The page of a week that rooms share (`lib/shared.ts`): its name and its days, painted with levels that have no
     temperature here, saved for every room that follows it; those rooms with their own temperature for each level,
     and one level set in all of them at once; and its removal, which leaves each room its week as its own. -->
<script lang="ts">
  import { type Command, type Outcome, outcomeWords } from '../lib/control.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import { degrees, zoneName } from '../lib/format.ts';
  import { nameFault } from '../lib/name.ts';
  import { href } from '../lib/route.ts';
  import {
    RoomWeeks,
    type SharedShape,
    levelsFor,
    levelsOf,
    noSharedWeek,
    roomsWords,
    setInAll,
  } from '../lib/shared.ts';
  import { type House, zonesInOrder } from '../lib/tree.ts';
  import { LEVELS, NORMAL, type Week, levelColour, levelValue, painted } from '../lib/week.ts';
  import Days from './Days.svelte';
  import DraftBar from './DraftBar.svelte';
  import Levels from './Levels.svelte';
  import Said from './Said.svelte';
  import Stepper from './Stepper.svelte';
  import Unfold from './Unfold.svelte';
  import { fold } from './moves.ts';

  let {
    at,
    house,
    live,
    ask,
    drafts,
  }: {
    /** Its place among the shared weeks. */
    at: number;
    house: House;
    /** Whether the feed is open: nothing can be read or saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const editor = drafts.sharedWeek(at);

  let shared = $derived(house.weeks?.[at] ?? null);
  /** The week shown: as edited, else as the root holds it. */
  let week = $derived($editor.draft ?? $editor.saved);
  let rooms = $derived(zonesInOrder(house.zones).filter(({ zone }) => shared?.rooms.includes(zone)));
  let locked = $derived(!live || $editor.busy === 'saving');
  let wrong = $derived(week && (week.name.trim() === '' ? 'It needs a name.' : nameFault(week.name)));

  /** The levels added here that no half hour is on yet: the root holds none such. */
  let added = $state<readonly number[]>([]);
  let levels = $derived(week ? [...new Set([...levelsOf(week), ...added])].sort((a, b) => a - b) : []);
  let chosen = $state<number | null>(null);
  /** The level a drag paints: the chosen one while it is there, else the first. */
  let brush = $derived(
    chosen !== null && (chosen === NORMAL || levels.includes(chosen)) ? chosen : (levels[0] ?? null),
  );

  /** The lowest level not there yet; `null` where every one is. */
  function free(): number | null {
    for (let level = 1; level < LEVELS; level += 1) if (!levels.includes(level)) return level;
    return null;
  }

  function addLevel() {
    const level = free();
    if (level === null) return;
    added = [...added, level];
    chosen = level;
  }

  function removeLevel(level: number) {
    added = added.filter((other) => other !== level);
    if (week) editor.edit({ ...week, cells: week.cells.map((cell) => (cell === level ? NORMAL : cell)) });
  }

  function paint(day: number, from: number, to: number, period: boolean) {
    if (!week) return;
    const level = brush === null || (brush === NORMAL && period) ? (levels[0] ?? free()) : brush;
    if (level === null) return;
    chosen = level;
    editor.edit(painted(week, day, from, to, level));
  }

  /** The temperature a room with the week `own` has for `level`, in words. */
  function inRoom(own: Week, level: number): string {
    const value = levelValue(own, level);
    return value === null ? 'as Normal' : degrees(value);
  }

  // The rooms' own weeks: what each has for a level.
  const weeks = new RoomWeeks((zone) => ask({ type: 'read_week', zone }));
  $effect(() => {
    weeks.feed(rooms, live);
  });
  let rows = $derived(
    rooms.map((room) => {
      const own = $weeks.get(room.zone)?.saved ?? null;
      return {
        room,
        own,
        // What a save gives it, where the week has a level it has not.
        given: week && own ? levelsFor(week, own, room).filter(({ had }) => !had) : [],
        error: $weeks.get(room.zone)?.error ?? null,
      };
    }),
  );
  let given = $derived($editor.draft ? rows.filter((row) => row.given.length > 0) : []);

  /** The levels that can be set in every room: those of the week as it is saved. */
  let settable = $derived($editor.saved ? [NORMAL, ...levelsOf($editor.saved)] : []);
  let level = $state<number | null>(null);
  /** The one chosen for that, while the week has it, else the first beside Normal. */
  let picked = $derived(level !== null && settable.includes(level) ? level : (settable[1] ?? NORMAL));
  /** The temperature chosen for it; `null` for the first room's. */
  let wanted = $state<number | null>(null);
  let value = $derived.by(() => {
    if (wanted !== null) return wanted;
    const [first] = rows;
    if (picked === NORMAL) return first?.room.normal ?? 20;
    return (first?.own && levelValue(first.own, picked)) ?? (first?.room.normal ?? 20) - 2;
  });
  let limits = $derived({
    min: Math.min(...rooms.map(({ min }) => min)),
    max: Math.max(...rooms.map(({ max }) => max)),
  });
  let setting = $state(false);
  let failed = $state<string | null>(null);

  async function setAll() {
    setting = true;
    failed = null;
    const { outcome, room } = await setInAll(ask, at, picked, value, rooms);
    setting = false;
    if (outcome.kind === 'done') wanted = null;
    else failed = `Not set in ${room ? zoneName(room) : 'a room'} and those after it. ${outcomeWords(outcome)}`;
  }

  let removing = $state(false);
  let kept = $state<string | null>(null);

  async function remove() {
    removing = true;
    kept = null;
    const outcome = await ask(noSharedWeek(at));
    removing = false;
    if (outcome.kind === 'done') location.hash = href({ view: 'settings' });
    else kept = outcomeWords(outcome);
  }
</script>

<a class="back" href={href({ view: 'settings' })}><span aria-hidden="true">‹</span> Settings</a>

{#if shared}
  <h1 class="page-title" data-shared="week-{at}/name">{shared.name}</h1>

  <section class="card">
    <div class="card-top">
      <div>
        <div class="label">A week that rooms share</div>
        <p class="hint">
          Blank is Normal. Every other level has its colour here and its temperature in each room that follows the week.
        </p>
      </div>
      <Said sign={$editor.said} />
    </div>

    {#if week}
      <div transition:fold>
        <label class="setting">
          <span>Its name</span>
          <input
            class="input"
            type="text"
            autocomplete="off"
            data-1p-ignore
            data-lpignore="true"
            aria-invalid={wrong !== null}
            disabled={locked}
            value={week.name}
            oninput={(event) => {
              editor.edit({ ...week, name: event.currentTarget.value });
            }}
          />
        </label>
        {#if wrong}<p class="failed" role="alert" transition:fold>{wrong}</p>{/if}
        <Levels
          normal={null}
          levels={levels.map((level) => ({ level, value: null, removable: true }))}
          {brush}
          {locked}
          full={free() === null}
          onbrush={(level: number) => {
            chosen = level;
          }}
          onremove={removeLevel}
          onadd={addLevel}
        />
        <Days
          {week}
          {levels}
          words={String}
          label={(level) => `Level ${level}`}
          normal="Normal"
          {locked}
          onedit={(week: SharedShape) => {
            editor.edit(week);
          }}
          onpaint={paint}
        />
      </div>
    {:else if $editor.error}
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
    {:else}
      <p class="hint"><span class="spinner" aria-hidden="true"></span> Reading the week…</p>
    {/if}

    {#if given.length > 0}
      <div class="given" transition:fold>
        <p class="hint">
          Rooms with no temperature for a level of it get one as it is saved, which can then be changed:
        </p>
        <ul>
          {#each given as { room, given: levels } (room.zone)}
            <li>
              <span>{zoneName(room)}</span>
              {#each levels as { level, value } (level)}{@render figure(level, degrees(value))}{/each}
            </li>
          {/each}
        </ul>
      </div>
    {/if}

    {#if $editor.draft}
      <DraftBar
        what="The week was"
        overtaken={$editor.overtaken}
        error={$editor.error}
        saving={$editor.busy === 'saving'}
        locked={locked || wrong !== null}
        save={rooms.length === 0 ? 'Save' : `Save for ${roomsWords(rooms.length)}`}
        ondiscard={() => {
          editor.discard();
        }}
        onsave={() => editor.save()}
      />
    {/if}
  </section>

  <section class="card">
    <div class="label">Rooms that follow it</div>
    {#if rooms.length === 0}
      <p class="hint">None yet. A room follows it from its own page, under Week.</p>
    {:else}
      <ul>
        {#each rows as { room, own, error } (room.zone)}
          <li transition:fold>
            <a class="room" href={href({ view: 'room', zone: room.zone })}>{zoneName(room)}</a>
            {@render figure(NORMAL, degrees(room.normal))}
            {#if own}
              {#each settable.filter((level) => level !== NORMAL) as level (level)}
                {@render figure(level, inRoom(own, level))}
              {/each}
            {:else if error}
              <span class="failed">{error}</span>
            {:else}
              <span class="spinner" aria-hidden="true"></span>
            {/if}
          </li>
        {/each}
      </ul>
      <div class="all" role="group" aria-label="Set a level in every room">
        <select
          class="input"
          aria-label="Level"
          disabled={!live || setting}
          value={picked}
          onchange={(event) => {
            level = Number(event.currentTarget.value);
            wanted = null;
          }}
        >
          {#each settable as level (level)}
            <option value={level}>{level === NORMAL ? 'Normal' : `Level ${level}`}</option>
          {/each}
        </select>
        <Stepper
          small
          typing
          label="Its temperature in every room"
          {value}
          min={limits.min}
          max={limits.max}
          disabled={!live || setting}
          onchange={(to: number) => {
            wanted = to;
          }}
        />
        <button type="button" class="button" disabled={!live || setting} onclick={() => void setAll()}>
          {#if setting}<span class="spinner" aria-hidden="true"></span> Setting…{:else}Set in {rooms.length === 1
              ? 'the room'
              : `all ${rooms.length} rooms`}{/if}
        </button>
      </div>
      <p class="hint">Within each room’s limits. Each room’s temperatures can be changed by themselves after.</p>
      {#if failed}<p class="failed" role="alert" transition:fold>{failed}</p>{/if}
    {/if}
  </section>

  <Unfold
    label="Remove this week"
    onopen={() => {
      kept = null;
    }}
  >
    {#snippet children(close)}
      <div class="label">Remove {shared.name}?</div>
      <p class="hint">
        {#if rooms.length === 0}
          No room follows it.
        {:else}
          {rooms.map(zoneName).join(', ')}: each keeps the days it has, as its own week.
        {/if}
      </p>
      {#if kept}<p class="failed" role="alert" transition:fold>{kept}</p>{/if}
      <div class="buttons">
        <button type="button" class="button" disabled={removing} onclick={close}>Keep it</button>
        <button type="button" class="button danger" disabled={!live || removing} onclick={() => void remove()}>
          {#if removing}<span class="spinner" aria-hidden="true"></span> Removing…{:else}Remove the week{/if}
        </button>
      </div>
    {/snippet}
  </Unfold>
{:else}
  <h1 class="page-title">No such week</h1>
  <p class="empty">It was taken away. The rooms that followed it have its days as their own.</p>
{/if}

{#snippet figure(level: number, words: string)}
  <span class="figure figures">
    <span
      class={['swatch', 'still', { normal: level === NORMAL }]}
      style:--level={levelColour(level)}
      aria-hidden="true"
    ></span>
    <span class="hidden">{level === NORMAL ? 'Normal' : `Level ${level}`}</span>
    {words}
  </span>
{/snippet}

<style>
  ul {
    margin: 10px 0 0;
    padding: 0;
    list-style: none;
  }
  li {
    min-height: 40px;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px 16px;
    font-size: 13.5px;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  .room {
    min-width: 140px;
    font-weight: 550;
  }
  .figure {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--muted);
  }
  .hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
  .given {
    margin-top: 14px;
  }
  .all {
    margin-top: 14px;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 12px;
  }
  .failed {
    margin: 8px 0 0;
    font-size: 13.5px;
    color: var(--bad);
  }
  .buttons {
    margin-top: 14px;
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .danger {
    color: #fff;
    background: var(--bad);
    border-color: transparent;
  }
</style>
