<!-- A temperature as it moves: each new reading is reached over a moment, the first shown as it is, and one that
     comes back after none moves on from where the last stood. -->
<script lang="ts">
  import { cubicOut } from 'svelte/easing';
  import { Tween } from 'svelte/motion';

  import { NONE } from '../lib/format.ts';

  let { value }: { value: number | null } = $props();

  const shown = new Tween(0, { duration: 900, easing: cubicOut });
  let shownOnce = false;
  $effect(() => {
    if (value === null) return;
    void shown.set(value, shownOnce ? undefined : { duration: 0 });
    shownOnce = true;
  });
</script>

<span class="figures">
  {#if value === null}
    <span class="none">{NONE}</span>
  {:else}
    {shown.current.toFixed(1)}<span class="deg">°</span>
  {/if}
</span>

<style>
  .deg {
    font-weight: 250;
    color: var(--muted);
  }
  .none {
    color: var(--faint);
  }
</style>
