<!-- Whose week a room has, in its week's card: its own, or that of a week that rooms share (`lib/shared.ts`), chosen
     from a list. Before it follows one, each level the week has is shown with the temperature it gets here: the
     room's own for it, else two degrees under Normal, and each can be changed. Taken off it, the room keeps the week
     as its own. -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import { Act, type Command, type Outcome, after, outcomeWords } from '../lib/control.ts';
  import { degrees } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import { href } from '../lib/route.ts';
  import {
    type SharedShape,
    followCommand,
    followed,
    joined,
    leaving,
    levelsFor,
    roomsWords,
    shapeOf,
  } from '../lib/shared.ts';
  import type { House } from '../lib/tree.ts';
  import { type Week, levelColour } from '../lib/week.ts';
  import { hasPeriods } from '../lib/weekcopy.ts';
  import Stepper from './Stepper.svelte';
  import { fold } from './moves.ts';

  let {
    zone,
    own,
    unsaved,
    house,
    live,
    ask,
  }: {
    zone: Zone;
    /** Its week as the root holds it. */
    own: Week;
    /** Whether that is being changed here, unsaved. */
    unsaved: boolean;
    house: House;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  /** The choice of a week of its own, beside the shared weeks' places. */
  const OWN = -1;

  let at = $derived(followed(house.weeks, zone.zone));
  let weeks = $derived((house.weeks ?? []).flatMap((week, i) => (week === null ? [] : [{ at: i, week }])));
  let follows = $derived(at === null ? null : (house.weeks?.[at] ?? null));

  /** What was chosen and is not done yet. */
  let chosen = $state<number | null>(null);
  /** The shared week chosen, while there is one there that the room does not follow. */
  let next = $derived(chosen === null || chosen === OWN || chosen === at ? null : (house.weeks?.[chosen] ?? null));
  /** The version of the shape to read for it. */
  let version = $derived(next === null || chosen === null ? null : `${chosen} ${next.shape}`);
  /** That shape as read, under its version. */
  let read = $state<{ version: string; shape: SharedShape } | null>(null);
  let unread = $state<string | null>(null);
  $effect(() => {
    const [of, week, name] = [version, chosen, next?.name ?? ''];
    if (of === null || week === null || !live || read?.version === of) return;
    unread = null;
    let stopped = false;
    void ask({ type: 'read_shared_week', week }).then((outcome) => {
      if (stopped) return;
      const shape = outcome.kind === 'done' ? shapeOf(outcome, name) : null;
      if (shape) read = { version: of, shape };
      else unread = outcome.kind === 'done' ? 'The root’s answer held no week.' : outcomeWords(outcome);
    });
    return () => {
      stopped = true;
    };
  });
  let shape = $derived(read?.version === version ? read.shape : null);

  /** The temperatures changed here, by level. */
  let changed = $state<Partial<Record<number, number>>>({});
  let levels = $derived(
    (shape ? levelsFor(shape, own, zone) : []).map((level) => ({
      ...level,
      value: changed[level.level] ?? level.value,
    })),
  );

  /** The levels the room has and that week does not. */
  let gone = $derived(shape ? leaving(shape, own) : []);

  /** Following one, or none, until the feed shows it. */
  const act = new Act<number>(after);
  $effect(() => {
    if (house.weeks) act.told();
  });
  onDestroy(() => {
    act.drop();
  });
  let locked = $derived(!live || unsaved || $act.busy !== null);

  function choose(to: number) {
    chosen = to === (at ?? OWN) ? null : to;
    changed = {};
    unread = null;
  }

  async function follow() {
    if (chosen === null) return;
    const to = chosen === OWN ? null : chosen;
    const command = followCommand(zone.zone, to, to === null ? new Map() : joined(levels, own));
    const taken = await act.do(
      chosen,
      () => ask(command),
      () => (at === to ? 'yes' : 'no'),
    );
    if (taken) chosen = null;
  }
</script>

{#if weeks.length > 0}
  <label class="setting">
    <span>Its days are</span>
    <select
      class="input"
      disabled={locked}
      value={String($act.busy ?? chosen ?? at ?? OWN)}
      onchange={(event) => {
        choose(Number(event.currentTarget.value));
      }}
    >
      <option value={String(OWN)}>Its own</option>
      {#each weeks as { at: i, week } (i)}
        <option value={String(i)}>{week.name}</option>
      {/each}
    </select>
  </label>

  {#if follows && at !== null && chosen === null}
    <p class="hint" transition:fold>
      {follows.rooms.length === 1 ? 'No other room follows' : `${roomsWords(follows.rooms.length)} follow`} it.
      <a href={href({ view: 'week', week: at })}>Change “{follows.name}”</a>
    </p>
  {/if}

  {#if chosen !== null && (chosen === OWN || next)}
    <div class="form" transition:fold>
      {#if next}
        <p class="hint">
          It gets the days of “{next.name}”, and each later change of them.
          {#if at === null && hasPeriods(own)}They replace the days it has.{/if}
        </p>
        {#if shape}
          {#if levels.length > 0}
            <p class="hint">This room’s temperatures for its levels:</p>
            <ul>
              {#each levels as { level, value, had } (level)}
                <li>
                  <span class="swatch still" style:--level={levelColour(level)} aria-hidden="true"></span>
                  <span>Level {level}</span>
                  <Stepper
                    small
                    typing
                    label="Level {level}’s temperature"
                    {value}
                    min={zone.min}
                    max={zone.max}
                    disabled={locked}
                    onchange={(to: number) => {
                      changed[level] = to;
                    }}
                  />
                  {#if !had}<span class="hint">New in this room</span>{/if}
                </li>
              {/each}
            </ul>
          {/if}
          {#each gone as { level, value } (level)}
            <p class="hint gone">
              <span class="swatch still" style:--level={levelColour(level)} aria-hidden="true"></span>
              <span>“{next.name}” has no level {level}: this room’s {degrees(value)} for it goes.</span>
            </p>
          {/each}
        {:else if unread}
          <p class="failed" role="alert">{unread}</p>
        {:else}
          <p class="hint"><span class="spinner" aria-hidden="true"></span> Reading the week…</p>
        {/if}
      {:else}
        <p class="hint">
          It keeps the days it has, as its own: later changes of “{follows?.name}” change this room no more.
        </p>
      {/if}
      <div class="buttons">
        <button
          type="button"
          class="button"
          disabled={$act.busy !== null}
          onclick={() => {
            chosen = null;
          }}
        >
          Cancel
        </button>
        <button
          type="button"
          class="button primary"
          disabled={locked || (chosen !== OWN && shape === null)}
          onclick={() => void follow()}
        >
          {#if $act.busy !== null}
            <span class="spinner" aria-hidden="true"></span> Setting…
          {:else if chosen === OWN}
            Give it its own
          {:else}
            Follow it
          {/if}
        </button>
      </div>
    </div>
  {/if}
  {#if unsaved}
    <p class="hint" transition:fold>Save or discard the changes below to choose another.</p>
  {/if}
  {#if $act.error}<p class="failed" role="alert" transition:fold>{$act.error}</p>{/if}
{/if}

<style>
  .setting {
    margin-top: 10px;
  }
  .form {
    padding-bottom: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    border-bottom: 1px solid var(--line);
  }
  .form .hint {
    margin: 0;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  li {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px 10px;
    font-size: 13.5px;
  }
  .gone {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .failed {
    margin: 8px 0 0;
    font-size: 13.5px;
    color: var(--bad);
  }
</style>
