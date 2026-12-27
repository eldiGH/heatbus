<!-- The rooms' overview: what wants a look, a room unit in no room among it (`lib/attention.ts`), Away in all of them at
     once (`Away.svelte`), then every room
     as a tile, in groups, and the way to a new one (`AddRoom.svelte`). A tile says only what a glance needs; a room's
     own page says the rest. -->
<script lang="ts">
  import { attention } from '../lib/attention.ts';
  import type { Command, Outcome } from '../lib/control.ts';
  import { heatingWords } from '../lib/format.ts';
  import { grouped } from '../lib/groups.ts';
  import type { View } from '../lib/link.ts';
  import { rootNow } from '../lib/time.ts';
  import { zonesInOrder } from '../lib/tree.ts';
  import { handState } from '../lib/manifold.ts';
  import AddRoom from './AddRoom.svelte';
  import Attention from './Attention.svelte';
  import Away from './Away.svelte';
  import RoomTile from './RoomTile.svelte';
  import { appear, fold, glide } from './moves.ts';

  let {
    view,
    now,
    live,
    ask,
  }: {
    view: View;
    now: number;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  let rootTime = $derived(rootNow(view.clock, now));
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

<!-- Where no room has a unit there is nothing to hold. -->
{#if view.house.away && zonesInOrder(view.house.zones).some((zone) => zone.unit !== null)}
  <Away away={view.house.away} house={view.house} now={rootTime ?? now} {live} {ask} />
{/if}

{#each groups as group (group.key)}
  <section data-pieces animate:glide>
    {#if groups.length > 1}
      <h2 class="label">{group.title}</h2>
    {/if}
    <div class="grid" data-pieces>
      {#each group.zones as zone (zone.zone)}
        <div animate:glide transition:appear>
          <RoomTile {zone} hand={handState(view.house, zone)} {rootTime} />
        </div>
      {/each}
    </div>
  </section>
{:else}
  <p class="empty" transition:fold>No room yet.</p>
{/each}

<AddRoom house={view.house} {live} {ask} />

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
