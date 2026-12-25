<!-- "Open" and "Close" for one channel, or for every loop of a room, by hand (`lib/valvetest.ts`), and "End" while it is
     so. -->
<script lang="ts">
  import { type Shown, type Target, type ValveTest, sameTarget } from '../lib/valvetest.ts';

  let {
    label,
    target,
    valves,
    shown,
    minutes,
    locked,
  }: {
    /** What they open and close: "Channel 1". */
    label: string;
    target: Target;
    /** The test of the coordinator with the valves. */
    valves: ValveTest;
    /** What that coordinator shows. */
    shown: Shown | null;
    /** For how long; `null` while what is typed is no length. */
    minutes: number | null;
    /** Whether nothing can be asked. */
    locked: boolean;
  } = $props();

  let asked = $derived($valves.asked);
  let mine = $derived(shown !== null && sameTarget(shown.target, target));
  let off = $derived(locked || asked !== undefined);

  async function start(open: boolean) {
    if (minutes !== null) await valves.want({ target, open, minutes });
  }
</script>

<span class="tries" role="group" aria-label="{label} by hand">
  {#each [true, false] as open (open)}
    {const on = $derived(mine && shown?.open === open)}
    <button
      type="button"
      class={{ button: true, on }}
      aria-pressed={on}
      disabled={off || minutes === null}
      onclick={() => start(open)}
    >
      {#if asked?.open === open && sameTarget(asked.target, target)}
        <span class="spinner" aria-hidden="true"></span>
      {/if}
      {open ? 'Open' : 'Close'}
    </button>
  {/each}
  {#if mine}
    <button type="button" class="button" disabled={off} onclick={() => valves.want(null)}>
      {#if asked === null}<span class="spinner" aria-hidden="true"></span>{/if}
      End
    </button>
  {/if}
</span>

<style>
  .tries {
    display: flex;
    gap: 6px;
  }
  .on {
    color: var(--warm);
    border-color: var(--warm);
  }
</style>
