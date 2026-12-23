<!-- Under the rooms, a button that opens into its form (`Unfold.svelte`): a new room made by its name (`lib/place.ts`, `freeZone`), which then opens, as it has no room
     unit and no loops yet and its page says where each is set. -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import type { Command, Outcome } from '../lib/control.ts';
  import { outcomeWords } from '../lib/control.ts';
  import { nameFault } from '../lib/name.ts';
  import { freeZone } from '../lib/place.ts';
  import { href } from '../lib/route.ts';
  import { zoneSettings } from '../lib/settings.ts';
  import type { House } from '../lib/tree.ts';
  import Unfold from './Unfold.svelte';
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

  let name = $state('');
  let saving = $state(false);
  let error = $state<string | null>(null);
  /** The room asked for and done, until the feed tells of it. */
  let made = $state<number | null>(null);
  let late: ReturnType<typeof setTimeout> | undefined;
  /** Whether this view is no longer shown. */
  let gone = false;
  /** How long a room made may take to be told of, ms, before its page opens without it. */
  const ARRIVES_MS = 3000;

  let free = $derived(freeZone(house));
  let wrong = $derived(nameFault(name));
  let locked = $derived(!live || saving);

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (free === null || locked || wrong !== null || name.trim() === '') return;
    const zone = free;
    saving = true;
    error = null;
    const outcome = await ask(zoneSettings(zone, { name }));
    // Another view was opened meanwhile: the room is made, and nobody is taken to it.
    if (gone) return;
    if (outcome.kind !== 'done') {
      saving = false;
      error = outcomeWords(outcome);
      return;
    }
    // The root says "done" at once and tells of the room with its next look at the house, up to a second later: its
    // page opens once the room is there, or after a while anyway, where it then says what it has.
    made = zone;
    late = setTimeout(open, ARRIVES_MS);
  }

  /** Opens the room just made. */
  function open() {
    if (made === null) return;
    const zone = made;
    made = null;
    clearTimeout(late);
    saving = false;
    location.hash = href({ view: 'room', zone });
  }

  $effect(() => {
    if (made !== null && house.zones.has(made)) open();
  });

  // Review, 23.12.2026: the wait outlived the view, and took whoever had gone on to Devices to the new room.
  onDestroy(() => {
    gone = true;
    clearTimeout(late);
  });
</script>

<Unfold
  label="+ Add a room"
  disabled={free === null}
  onopen={() => {
    name = '';
    error = null;
  }}
>
  {#snippet children(close)}
    <form onsubmit={save}>
      <div class="label">A new room</div>
      <label class="setting">
        <span>Its name</span>
        <input class="input" type="text" autocomplete="off" disabled={locked} bind:value={name} />
      </label>
      <p class="hint">Its room unit and its loops are chosen on its page, which opens next.</p>
      {#if wrong ?? error}
        <p class="failed" transition:fold role="alert">{wrong ?? error}</p>
      {/if}
      <div class="buttons">
        <button type="button" class="button" disabled={saving} onclick={close}>Cancel</button>
        <button type="submit" class="button primary" disabled={locked || wrong !== null || name.trim() === ''}>
          {#if saving}<span class="spinner" aria-hidden="true"></span> Adding…{:else}Add the room{/if}
        </button>
      </div>
    </form>
  {/snippet}
</Unfold>

<style>
  .failed {
    margin: 8px 0 0;
    font-size: 13px;
    color: var(--bad);
  }
  .buttons {
    margin-top: 14px;
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
</style>
