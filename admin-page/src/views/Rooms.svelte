<!-- The rooms' overview: what wants a look, then every room as a tile, in groups. A tile says only what a glance
     needs; a room's own page says the rest. -->
<script lang="ts">
  import { attention } from '../lib/attention.ts';
  import { heatingWords } from '../lib/format.ts';
  import { grouped } from '../lib/groups.ts';
  import type { View } from '../lib/link.ts';
  import { zonesInOrder } from '../lib/tree.ts';
  import Attention from './Attention.svelte';
  import RoomTile from './RoomTile.svelte';
  import { appear, fold, glide } from './moves.ts';

  let { view }: { view: View } = $props();

  let groups = $derived(grouped(view.house.zones, view.house.layout));
  let summary = $derived(heatingWords(zonesInOrder(view.house.zones)));
  let items = $derived(attention(view.house, view.clock));
</script>

<div class="page-heading">
  <h1 class="page-title">Rooms</h1>
  {#if summary !== null}
    <span class="summary figures" in:appear>{summary}</span>
  {/if}
</div>

<Attention {items} />

{#each groups as group (group.key)}
  <section data-pieces animate:glide>
    {#if groups.length > 1}
      <h2 class="label">{group.title}</h2>
    {/if}
    <div class="grid" data-pieces>
      {#each group.zones as zone (zone.zone)}
        <div animate:glide transition:appear>
          <RoomTile {zone} />
        </div>
      {/each}
    </div>
  </section>
{:else}
  <p class="empty" transition:fold>No zone is in use yet.</p>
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
