<!-- Which room a room unit is in, on its page and where the rooms announce one in none: given to a room that has no
     unit, made a new room, or taken out of its room (`lib/place.ts`). Once the root took it, the feed tells of it. -->
<script lang="ts">
  import type { Command, Outcome } from '../lib/control.ts';
  import { outcomeWords } from '../lib/control.ts';
  import { zoneName } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import { nameFault } from '../lib/name.ts';
  import { freeZone, placeSettings, roomsWithoutUnit, vacancyWords } from '../lib/place.ts';
  import { zoneSettings } from '../lib/settings.ts';
  import type { House } from '../lib/tree.ts';
  import { MOVE_MS } from '../lib/motion.ts';
  import { follow } from './follow.ts';
  import { fold, lasting } from './moves.ts';

  let {
    unit,
    current,
    house,
    live,
    ask,
  }: {
    /** The unit's path. */
    unit: string;
    /** The room it is in, where in one. */
    current?: Zone | undefined;
    house: House;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  /** What was chosen: a room by its number, a new one, or none; `null` until something was. */
  let chosen = $state<number | 'new' | 'none' | null>(null);
  let name = $state('');
  let saving = $state(false);
  let error = $state<string | null>(null);
  let form = $state<HTMLFormElement>();

  let rooms = $derived(roomsWithoutUnit(house).filter(({ zone }) => zone.zone !== current?.zone));
  /** The choice as it stands: the room it is in, or a new one, until another is made; a room chosen may have got a
      unit meanwhile. */
  let choice = $derived.by(() => {
    const standing = current ? current.zone : 'new';
    if (chosen === null || (chosen === 'none' && !current)) return standing;
    if (typeof chosen === 'number' && !rooms.some(({ zone }) => zone.zone === chosen)) return standing;
    return chosen;
  });
  let free = $derived(freeZone(house));
  /** Whether it stays where it is. */
  let same = $derived(choice === current?.zone);
  let wrong = $derived.by(() => {
    if (same) return null;
    if (current?.name === null) {
      return `${zoneName(current)} would be left with neither a unit nor a name: give it a name first.`;
    }
    return choice === 'new' ? nameFault(name) : null;
  });
  let locked = $derived(!live || saving);

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (locked || same || wrong !== null) return;
    let command: Command;
    if (choice === 'none') {
      if (!current) return;
      command = placeSettings(current.zone, { unit: '' });
    } else if (choice === 'new') {
      if (free === null) return;
      command = { ...zoneSettings(free, { name }), unit };
    } else {
      command = placeSettings(choice, { unit });
    }
    saving = true;
    error = null;
    const outcome = await ask(command);
    saving = false;
    if (outcome.kind === 'done') chosen = null;
    else error = outcomeWords(outcome);
  }
</script>

<form onsubmit={save} bind:this={form}>
  {#if current !== undefined || rooms.length > 0}
    <label class="setting" transition:fold>
      <span>Room</span>
      <select
        class="input"
        disabled={locked}
        value={String(choice)}
        onchange={(event) => {
          const { value } = event.currentTarget;
          chosen = value === 'new' || value === 'none' ? value : Number(value);
          // What the choice opens under it grows past a small window's end.
          if (form) follow(form, lasting(MOVE_MS));
        }}
      >
        {#if current}<option value={String(current.zone)}>{zoneName(current)}</option>{/if}
        {#each rooms as vacancy (vacancy.zone.zone)}
          <option value={String(vacancy.zone.zone)}>{vacancyWords(vacancy)}</option>
        {/each}
        <option value="new">A new room</option>
        {#if current}<option value="none">No room</option>{/if}
      </select>
    </label>
  {/if}
  {#if choice === 'new'}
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
  {#if current && !same && wrong === null}
    <p class="loss" transition:fold>{zoneName(current)} is left without a room unit.</p>
  {/if}
  {#if wrong ?? error}
    <p class="failed" transition:fold role="alert">{wrong ?? error}</p>
  {/if}
  {#if !same}
    <div transition:fold>
      <button
        type="submit"
        class="button primary"
        disabled={locked || wrong !== null || (choice === 'new' && free === null)}
      >
        {#if saving}
          <span class="spinner" aria-hidden="true"></span> Saving…
        {:else if choice === 'none'}
          Take it out of the room
        {:else if choice === 'new'}
          Make it a room
        {:else}
          {current ? 'Move it to this room' : 'Give it to this room'}
        {/if}
      </button>
    </div>
  {/if}
</form>

<style>
  .failed,
  .loss {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--bad);
  }
  .loss {
    color: var(--wait);
  }
  .button {
    margin-top: 8px;
  }
</style>
