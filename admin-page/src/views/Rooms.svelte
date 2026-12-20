<!-- The rooms' overview: what wants a look, then every room as a tile, in groups. A tile says only what a glance
     needs; a room's own page says the rest. -->
<script lang="ts">
  import { flip } from 'svelte/animate';
  import { fade } from 'svelte/transition';

  import { attention } from '../lib/attention.ts';
  import { heating as heats } from '../lib/format.ts';
  import { grouped, groupTitle } from '../lib/groups.ts';
  import type { View } from '../lib/link.ts';
  import { zonesInOrder } from '../lib/tree.ts';
  import Attention from './Attention.svelte';
  import RoomTile from './RoomTile.svelte';

  let { view }: { view: View } = $props();

  let zones = $derived(zonesInOrder(view.house.zones));
  let groups = $derived(grouped(view.house.zones));
  let heating = $derived(zones.filter(heats).length);
  let items = $derived(attention(view.house, view.clock));
</script>

<div class="page-heading">
  <h1 class="page-title">Rooms</h1>
  {#if zones.length > 0}
    <span class="summary figures" in:fade>
      {heating === 0 ? 'None heating' : `${heating} of ${zones.length} heating`}
    </span>
  {/if}
</div>

<Attention {items} />

{#each groups as group (group.coordinator)}
  <section animate:flip={{ duration: 300 }}>
    {#if groups.length > 1}
      <h2 class="label">{groupTitle(group)}</h2>
    {/if}
    <div class="grid">
      {#each group.zones as zone (zone.zone)}
        <div animate:flip={{ duration: 400 }} in:fade={{ duration: 300 }} out:fade={{ duration: 200 }}>
          <RoomTile {zone} />
        </div>
      {/each}
    </div>
  </section>
{:else}
  <p class="empty">No zone is in use yet.</p>
{/each}

<style>
  h2 {
    margin: 0 0 10px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(168px, 1fr));
    gap: 12px;
  }
  @media (width < 420px) {
    .grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: 10px;
    }
  }
</style>
