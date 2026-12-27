<!-- The weeks that rooms share, in the settings (`lib/shared.ts`): each with the rooms that follow it and the way to its
     own page (`SharedWeek.svelte`), and a new one, made by its name, all Normal or as a room's week is now. -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import { Act, type Command, type Outcome, after } from '../lib/control.ts';
  import { onDuty, zoneName } from '../lib/format.ts';
  import { nameFault } from '../lib/name.ts';
  import { href } from '../lib/route.ts';
  import { SHARED_WEEKS, roomsWords, sharedWeekCommand } from '../lib/shared.ts';
  import { type House, zonesInOrder } from '../lib/tree.ts';
  import { BLANK, weekOf } from '../lib/week.ts';
  import { fold } from './moves.ts';

  let {
    house,
    live,
    ask,
  }: {
    house: House;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  let weeks = $derived((house.weeks ?? []).flatMap((week, at) => (week === null ? [] : [{ at, week }])));
  let free = $derived(house.weeks?.indexOf(null) ?? -1);
  let rooms = $derived(zonesInOrder(house.zones).filter((zone) => !onDuty(zone)));

  let adding = $state(false);
  let name = $state('');
  /** The room whose week it begins as, by its number; -1 for Normal all week. */
  let from = $state(-1);
  let wrong = $derived(nameFault(name));

  /** The one being made, by its place, until the feed tells of it. */
  const act = new Act<number>(after);
  /** The one made, whose page opens once the feed tells of it. */
  let made = $state<number | null>(null);
  let locked = $derived(!live || $act.busy !== null);
  $effect(() => {
    if (!house.weeks) return;
    act.told();
    if (made !== null && (house.weeks[made] ?? null) !== null) location.hash = href({ view: 'week', week: made });
  });
  onDestroy(() => {
    act.drop();
    made = null;
  });

  async function send(at: number): Promise<Outcome> {
    if (from === -1) return ask(sharedWeekCommand(at, { name, cells: BLANK.cells }));
    const read = await ask({ type: 'read_week', zone: from });
    if (read.kind !== 'done') return read;
    const week = weekOf(read);
    return week === null ? { kind: 'lost' } : ask(sharedWeekCommand(at, { name, cells: week.cells }));
  }

  async function add(event: SubmitEvent) {
    event.preventDefault();
    if (locked || free < 0 || wrong !== null || name.trim() === '') return;
    const at = free;
    const taken = await act.do(
      at,
      () => send(at),
      () => ((house.weeks?.[at] ?? null) === null ? 'no' : 'yes'),
    );
    if (taken) made = at;
  }
</script>

{#if house.weeks}
  <section class="card">
    <div class="label">Weeks that rooms share</div>
    <p class="hint">
      Which level applies when, the same in every room that follows the week; the temperatures stay each room’s. A room
      follows one from its own page, under Week.
    </p>
    <ul>
      {#each weeks as { at, week } (at)}
        <li transition:fold>
          <a href={href({ view: 'week', week: at })}>
            <span class="name" data-shared="week-{at}/name">{week.name}</span>
            <span class="hint">{week.rooms.length === 0 ? 'No room follows it' : roomsWords(week.rooms.length)}</span>
            <span aria-hidden="true">›</span>
          </a>
        </li>
      {/each}
    </ul>

    {#if adding}
      <form onsubmit={add} transition:fold>
        <label class="setting">
          <span>Its name</span>
          <input
            class="input"
            type="text"
            autocomplete="off"
            data-1p-ignore
            data-lpignore="true"
            disabled={locked}
            bind:value={name}
          />
        </label>
        <label class="setting">
          <span>It begins as</span>
          <select class="input" disabled={locked} bind:value={from}>
            <option value={-1}>Normal all week</option>
            {#each rooms as zone (zone.zone)}
              <option value={zone.zone}>{zoneName(zone)}’s week</option>
            {/each}
          </select>
        </label>
        {#if wrong ?? $act.error}
          <p class="failed" role="alert" transition:fold>{wrong ?? $act.error}</p>
        {/if}
        <div class="buttons">
          <button
            type="button"
            class="button"
            disabled={$act.busy !== null}
            onclick={() => {
              adding = false;
            }}
          >
            Cancel
          </button>
          <button type="submit" class="button primary" disabled={locked || wrong !== null || name.trim() === ''}>
            {#if $act.busy !== null}<span class="spinner" aria-hidden="true"></span> Adding…{:else}Add the week{/if}
          </button>
        </div>
      </form>
    {:else}
      <div class="add" transition:fold>
        <button
          type="button"
          class="button"
          disabled={!live || free < 0}
          onclick={() => {
            [adding, name, from] = [true, '', -1];
          }}
        >
          Add a week
        </button>
        {#if free < 0}<span class="hint">{SHARED_WEEKS} weeks are the most.</span>{/if}
      </div>
    {/if}
  </section>
{/if}

<style>
  .card {
    max-width: 640px;
  }
  ul {
    margin: 10px 0 0;
    padding: 0;
    list-style: none;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  a {
    min-height: 44px;
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .name {
    margin-right: auto;
    font-weight: 550;
  }
  a .hint {
    margin: 0;
  }
  .add {
    margin-top: 14px;
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .buttons {
    margin-top: 10px;
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .failed {
    margin: 8px 0 0;
    font-size: 13px;
    color: var(--bad);
  }
</style>
