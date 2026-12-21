<!-- A room unit in no room yet, on its page: given to a room that has none, or made a new one (`lib/place.ts`). Once
     the root took it, the feed tells of the room, and its link stands here instead. -->
<script lang="ts">
  import type { Command, Outcome } from '../lib/control.ts';
  import { outcomeWords } from '../lib/control.ts';
  import { zoneName } from '../lib/format.ts';
  import { nameFault } from '../lib/name.ts';
  import { freeZone, roomsWithoutUnit } from '../lib/place.ts';
  import { zoneSettings } from '../lib/settings.ts';
  import type { House } from '../lib/tree.ts';
  import { fold } from './moves.ts';

  let {
    unit,
    house,
    live,
    ask,
  }: {
    /** The unit's path. */
    unit: string;
    house: House;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  /** The room chosen, by number; `null` for a new one. */
  let chosen = $state<number | null>(null);
  let name = $state('');
  let saving = $state(false);
  let error = $state<string | null>(null);

  let rooms = $derived(roomsWithoutUnit(house));
  /** The room chosen may have got a unit meanwhile. */
  let room = $derived(rooms.find((zone) => zone.zone === chosen));
  let free = $derived(freeZone(house));
  let wrong = $derived(room ? null : nameFault(name));
  let locked = $derived(!live || saving);

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const zone = room ? room.zone : free;
    if (zone === null || locked || wrong !== null) return;
    saving = true;
    error = null;
    const outcome = await ask({ ...zoneSettings(zone, room ? {} : { name }), unit });
    saving = false;
    if (outcome.kind !== 'done') error = outcomeWords(outcome);
  }
</script>

<p class="empty">In no room yet: nothing heats by it.</p>
<form onsubmit={save}>
  {#if rooms.length > 0}
    <label class="setting" transition:fold>
      <span>Room</span>
      <select
        class="input"
        disabled={locked}
        value={room?.zone ?? ''}
        onchange={(event) => {
          const { value } = event.currentTarget;
          chosen = value === '' ? null : Number(value);
        }}
      >
        <option value="">A new room</option>
        {#each rooms as zone (zone.zone)}<option value={zone.zone}>{zoneName(zone)}</option>{/each}
      </select>
    </label>
  {/if}
  {#if !room}
    <label class="setting" transition:fold>
      <span>Its name</span>
      <input
        class="input"
        type="text"
        autocomplete="off"
        placeholder={free === null ? '' : `Zone ${free + 1}`}
        aria-invalid={wrong !== null}
        disabled={locked}
        bind:value={name}
      />
    </label>
  {/if}
  {#if wrong ?? error}
    <p class="failed" transition:fold role="alert">{wrong ?? error}</p>
  {/if}
  <button type="submit" class="button primary" disabled={locked || wrong !== null || (!room && free === null)}>
    {#if saving}<span class="spinner" aria-hidden="true"></span> Saving…{:else}{room
        ? 'Give it to this room'
        : 'Make it a room'}{/if}
  </button>
</form>

<style>
  .empty {
    margin-top: 10px;
  }
  .failed {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--bad);
  }
  .button {
    margin-top: 8px;
  }
</style>
