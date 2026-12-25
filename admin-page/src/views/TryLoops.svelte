<!-- Every loop of a room opened or closed by hand from its page, for as long as chosen (`lib/valvetest.ts`): whether the
     right loops are set to it shows at the manifold, and at the floor. -->
<script lang="ts">
  import { onDestroy, untrack } from 'svelte';

  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { zoneName } from '../lib/format.ts';
  import type { Device, Zone } from '../lib/messages.ts';
  import { LENGTHS, ValveTest, testOf } from '../lib/valvetest.ts';
  import Tries from './Tries.svelte';
  import TryLength from './TryLength.svelte';
  import { fold } from './moves.ts';

  let {
    zone,
    board,
    live,
    ask,
  }: {
    zone: Zone;
    /** The coordinator with its loops, where the feed tells it. */
    board: Device | undefined;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const valves = new ValveTest(
    untrack(() => zone.board),
    { ask: (command) => ask(command), after },
  );
  let channels = $derived(board?.channels ?? []);
  $effect(() => {
    valves.feed(channels);
  });
  onDestroy(() => {
    valves.drop();
  });
  let shown = $derived(testOf(channels));
  let trying = $state(false);
  let minutes = $state<number | null>(LENGTHS[0]);
  let locked = $derived(!live || !board || board.stale);
</script>

<div class="try">
  <button
    type="button"
    class="button"
    disabled={!trying && locked}
    aria-expanded={trying}
    onclick={() => {
      trying = !trying;
    }}
  >
    {trying ? 'Done' : 'Try its loops'}
  </button>
  {#if trying}
    <div transition:fold>
      <p class="hint">
        Opens or closes all of them, to see at the manifold that they are the right ones. A valve takes some minutes to
        move. They go back to what the room needs by themselves.
      </p>
      <TryLength bind:minutes />
      <Tries label={zoneName(zone)} target={{ zone: zone.zone }} {valves} {shown} {minutes} {locked} />
      {#if $valves.error}<p class="wrong" role="alert" transition:fold>{$valves.error}</p>{/if}
    </div>
  {/if}
</div>

<style>
  .try {
    padding: 2px 0 14px;
  }
  .hint {
    margin: 10px 0 0;
  }
  .wrong {
    margin: 8px 0 0;
    font-size: 13px;
    color: var(--wait);
  }
</style>
