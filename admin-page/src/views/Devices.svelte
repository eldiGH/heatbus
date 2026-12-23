<!-- The devices the root holds, as the house is wired (`Infra.svelte`): each with whether it answers, its firmware
     and errors, and where its update stands while it does not run the release. Above them the release itself
     (`Release.svelte`). -->
<script lang="ts">
  import type { Command, Outcome } from '../lib/control.ts';
  import type { House } from '../lib/tree.ts';
  import { overview, progress, whileLost } from '../lib/updates.ts';
  import type { Upload } from '../lib/upload.ts';
  import Release from './Release.svelte';
  import { hasFree, infra } from '../lib/infra.ts';
  import Infra from './Infra.svelte';
  import { appear, fold } from './moves.ts';

  let {
    house,
    now,
    live,
    ask,
    upload,
  }: {
    house: House;
    /** The page's clock, each second: a trial's bar goes by it. */
    now: number;
    /** Whether the feed is open. */
    live: boolean;
    /** Ask the root for a command (`Link.ask`). */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's one upload of a release. */
    upload: Upload;
  } = $props();

  let o = $derived(overview(live ? house : whileLost(house)));

  let rows = $derived(
    o.rows.map((row) => ({ ...row, bar: progress(row.standing, house.trials.get(row.device.path), now) })),
  );

  /** Whether a port with nothing on it has a line of its own, as this browser was last told. */
  const SPARE_KEY = 'heatbus-free-ports';
  let spare = $state(localStorage.getItem(SPARE_KEY) === 'shown');
  $effect(() => {
    localStorage.setItem(SPARE_KEY, spare ? 'shown' : 'hidden');
  });
  let wiring = $derived(infra(live ? house : whileLost(house)));
  let updates = $derived(new Map(rows.map(({ device, standing, bar }) => [device.path, { standing, bar }])));

  let silent = $derived(rows.filter(({ device }) => device.stale).length);
</script>

<div class="page-heading">
  <h1 class="page-title">Devices</h1>
  {#if rows.length > 0}
    <span class="summary figures" in:appear>
      {silent === 0 ? `All ${rows.length} answer` : `${silent} of ${rows.length} silent`}
    </span>
  {/if}
</div>

{#if rows.length > 0}
  <Release overview={o} {live} {ask} {upload} />
{/if}

{#if wiring}
  <Infra root={wiring} {spare} {updates} release={o.release} />
  {#if hasFree(wiring)}
    <label class="spare"><input type="checkbox" bind:checked={spare} /> Show free ports</label>
  {/if}
{:else}
  <section class="card">
    <p class="empty" transition:fold>None yet.</p>
  </section>
{/if}

<style>
  .spare {
    align-self: flex-start;
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    color: var(--muted);
  }

  .card {
    padding: 8px 20px;
  }
</style>
