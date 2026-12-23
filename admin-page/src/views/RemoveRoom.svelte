<!-- At the end of a room's page, a button that opens into its question (`Unfold.svelte`): the room taken out of use (`lib/place.ts`, `removal`), once it was said what goes
     with it; then the rooms open. -->
<script lang="ts">
  import type { Command, Outcome } from '../lib/control.ts';
  import { outcomeWords } from '../lib/control.ts';
  import { zoneName } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import { removal } from '../lib/place.ts';
  import { href } from '../lib/route.ts';
  import type { House } from '../lib/tree.ts';
  import Unfold from './Unfold.svelte';
  import { fold } from './moves.ts';

  let {
    zone,
    house,
    live,
    ask,
  }: {
    zone: Zone;
    house: House;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  let removing = $state(false);
  let error = $state<string | null>(null);

  /** What goes with the room, beside its settings. */
  let freed = $derived(
    [zone.unit === null ? null : 'its room unit is left in no room', zone.channels === 0 ? null : 'its loops are free']
      .filter((part) => part !== null)
      .join(', and '),
  );

  async function remove() {
    removing = true;
    error = null;
    for (const command of removal(house, zone)) {
      const outcome = await ask(command);
      if (outcome.kind !== 'done') {
        removing = false;
        error = outcomeWords(outcome);
        return;
      }
    }
    removing = false;
    location.hash = href({ view: 'rooms' });
  }
</script>

<Unfold
  label="Remove this room"
  onopen={() => {
    error = null;
  }}
>
  {#snippet children(close)}
    <div class="label">Remove {zoneName(zone)}?</div>
    <p class="said">
      Nothing heats it any more{freed === '' ? '' : `: ${freed}`}. Its name, its week, its limits and its other settings
      are forgotten.
    </p>
    {#if error}
      <p class="failed" transition:fold role="alert">{error}</p>
    {/if}
    <div class="buttons">
      <button type="button" class="button" disabled={removing} onclick={close}>Keep it</button>
      <button type="button" class="button danger" disabled={!live || removing} onclick={remove}>
        {#if removing}<span class="spinner" aria-hidden="true"></span> Removing…{:else}Remove the room{/if}
      </button>
    </div>
  {/snippet}
</Unfold>

<style>
  .said {
    margin: 6px 0 0;
  }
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
  .danger {
    color: #fff;
    background: var(--bad);
    border-color: transparent;
  }
</style>
