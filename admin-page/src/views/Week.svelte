<!-- A room's week of levels (`lib/week.ts`): its levels in a row (`Levels.svelte`), each with its colour and its
     temperature, and its days (`Days.svelte`), painted with the level chosen. Changes are a draft until saved, and the
     whole week is then sent at once, its levels with it. A saved week can be copied to other rooms
     (`CopyWeek.svelte`). A room can follow a week that rooms share instead (`FollowWeek.svelte`, `lib/shared.ts`): the
     days are then that one's, changed on its own page, and only the temperatures are changed here. -->
<script lang="ts">
  import type { Command, Outcome } from '../lib/control.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import { degrees } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import type { House } from '../lib/tree.ts';
  import { followed, levelsOf } from '../lib/shared.ts';
  import {
    NORMAL,
    type Week,
    changeWords,
    freeLevel,
    levelColour,
    levelValue,
    levelsInUse,
    newValue,
    painted,
    withLevel,
    withoutLevel,
  } from '../lib/week.ts';
  import CopyWeek from './CopyWeek.svelte';
  import Days from './Days.svelte';
  import DraftBar from './DraftBar.svelte';
  import FollowWeek from './FollowWeek.svelte';
  import Levels from './Levels.svelte';
  import Said from './Said.svelte';
  import { appear, fold } from './moves.ts';

  let {
    zone,
    house,
    live,
    ask,
    drafts,
    now,
  }: {
    zone: Zone;
    house: House;
    /** The time by the root's clock, else this browser's, in ms since the Unix epoch. */
    now: number;
    /** Whether the feed is open: nothing can be read or saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const editor = drafts.week(zone.zone);

  /** The week shown: as edited, else as the root holds it. */
  let week = $derived($editor.draft ?? $editor.saved);
  /** The levels in use beside Normal, each with its temperature. */
  let levels = $derived(week ? levelsInUse(week).map((level) => ({ level, value: levelValue(week, level) ?? 0 })) : []);
  /** Those of them that the week has a half hour on. */
  let used = $derived(week ? levelsOf(week) : []);
  /** Where the levels in use were last changed from, as the root noted it: those of which it noted anything. */
  let changes = $derived(
    [{ level: NORMAL, value: zone.normal }, ...levels].flatMap(({ level, value }) => {
      const change = $editor.changed[level];
      return change ? [{ level, value, words: changeWords(change, now) }] : [];
    }),
  );
  /** The shared week it follows, by its place; `null` for a week of its own. */
  let at = $derived(followed(house.weeks, zone.zone));
  /** The levels that the shared week has and this room no temperature for: Normal applies in their half hours. */
  let bare = $derived(
    at === null ? [] : $editor.bare.filter((level) => week !== null && levelValue(week, level) === null),
  );
  let locked = $derived(!live || $editor.busy === 'saving');

  /** The level chosen to paint with; `null` until one is chosen: then the first in use. */
  let chosen = $state<number | null>(null);
  /** The level a drag paints, and a new period is on: the chosen one while it is in use, else the first there is. */
  let brush = $derived(
    chosen !== null && (chosen === NORMAL || levels.some(({ level }) => level === chosen))
      ? chosen
      : (levels[0]?.level ?? null),
  );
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

  /** Put `day`'s cells from `from` up to `to` on the level chosen, one added where there is none yet; where they are a
   * `period` added, Normal, chosen to erase with, makes none, and the first level does. */
  function paint(day: number, from: number, to: number, period: boolean) {
    if (!week) return;
    const first = levels[0]?.level;
    const on = brush !== NORMAL || !period ? toPaint(week) : first === undefined ? added(week) : { week, level: first };
    if (!on) return;
    chosen = on.level;
    editor.edit(painted(on.week, day, from, to, on.level));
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

  /** The temperature of `level` in the week shown, in words. */
  function words(level: number): string {
    return degrees((week && levelValue(week, level)) ?? zone.normal);
  }
</script>

<section class="card">
  <div class="top">
    <div>
      <div class="label">Week</div>
      <p class="hint">
        {#if at === null}
          Blank is Normal, {degrees(zone.normal)}. Every other level has its colour and its temperature, which applies
          in each of its half hours.
        {:else}
          Its days are those of a week that rooms share. The temperatures are this room’s own.
        {/if}
      </p>
    </div>
    <Said sign={$editor.said} />
  </div>

  {#if week}
    <div class="part" transition:fold>
      {#if $editor.saved}
        <FollowWeek {zone} own={$editor.saved} unsaved={$editor.draft !== null} {house} {live} {ask} />
      {/if}
      <!-- A shared week's levels are set on its page: here one that it does not have can go. -->
      <Levels
        normal={degrees(zone.normal)}
        levels={levels.map((level) => ({ ...level, removable: at === null || !used.includes(level.level) }))}
        {...at === null ? { brush, onadd: addLevel } : {}}
        {locked}
        min={zone.min}
        max={zone.max}
        full={freeLevel(week) === null}
        onbrush={(level: number) => {
          chosen = level;
        }}
        onset={setLevel}
        onremove={removeLevel}
      />
      {#each bare as level (level)}
        <p class="bare" transition:fold>
          <span class="swatch still" style:--level={levelColour(level)} aria-hidden="true"></span>
          Level {level} has no temperature in this room: Normal applies in its half hours.
          <button
            type="button"
            class="button"
            disabled={locked}
            onclick={() => {
              setLevel(level, newValue(week, zone.normal, zone.min, zone.max));
            }}
          >
            Give it one
          </button>
        </p>
      {/each}
      {#if changes.length > 0}
        <ul class="changes" aria-label="Where each level was last changed">
          {#each changes as { level, value: degreesThen, words } (level)}
            <li transition:appear>
              <span
                class={['swatch', 'still', { normal: level === NORMAL }]}
                style:--level={levelColour(level)}
                aria-hidden="true"
              ></span>
              {level === NORMAL ? 'Normal' : degrees(degreesThen)}: changed {words}
            </li>
          {/each}
        </ul>
      {/if}

      <Days
        {week}
        levels={levels.map(({ level }) => level)}
        {words}
        label={(level: number) => `${level} · ${words(level)}`}
        normal="Normal"
        {locked}
        still={at !== null}
        onedit={(week: Week) => {
          editor.edit(week);
        }}
        onpaint={paint}
      />
      {#if at === null}
        <p class="hint mouse">Choose a level and drag across a day to paint it; press a day to change it.</p>
      {/if}
      {#if $editor.saved}
        <CopyWeek {zone} week={$editor.saved} unsaved={$editor.draft !== null} {house} {live} {ask} />
      {/if}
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
  .top {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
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
  .bare {
    margin: 10px 0 0;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px 8px;
    font-size: 13.5px;
    color: var(--wait);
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
</style>
