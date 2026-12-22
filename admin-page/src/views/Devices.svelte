<!-- The devices the root holds, as a tree: each with whether it answers, its firmware and errors, and where its
     update stands while it does not run the release, leading to its own page. Above them the release itself
     (`Release.svelte`). -->
<script lang="ts">
  import { HEALTH_WORDS, health } from '../lib/attention.ts';
  import { degrees, deviceName, errorWords, pathWords } from '../lib/format.ts';
  import type { Command, Outcome } from '../lib/control.ts';
  import type { House } from '../lib/tree.ts';
  import { href, itemOf } from '../lib/route.ts';
  import { zoneOf } from '../lib/tree.ts';
  import { isFailure, overview, progress, standingWords, whileLost } from '../lib/updates.ts';
  import type { Upload } from '../lib/upload.ts';
  import Progress from './Progress.svelte';
  import Release from './Release.svelte';
  import { appear, fold } from './moves.ts';
  import Rows from './Rows.svelte';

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
  type Row = (typeof rows)[number];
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

<section class="card">
  {#if rows.length === 0}
    <p class="empty" transition:fold>None yet.</p>
  {:else}
    <Rows items={rows} key={({ device }: Row) => device.path}>
      {#snippet row({ device, depth, standing, bar }: Row)}
        <a
          class="row-link"
          style:--depth={depth}
          href={href({ view: 'device', path: device.path })}
          data-shared="{itemOf({ view: 'device', path: device.path })}/card"
        >
          <span class={{ branch: depth > 0 }} aria-hidden="true"></span>
          <span class="dot {health(device)}" title={HEALTH_WORDS[health(device)]}></span>
          <span class="what">
            <span class="name" data-shared="{itemOf({ view: 'device', path: device.path })}/name">
              {deviceName(device, zoneOf(house.zones, device.path))}
            </span>
            <span class="sub">
              {pathWords(device.path)}
              {#if device.firmware}· {device.firmware}{/if}
              {#if device.stale}· does not answer{/if}
            </span>
            {#if device.errors.length > 0}
              <span class="errors" transition:fold>{errorWords(device.errors)}</span>
            {/if}
            {#if standing.kind !== 'current' && standing.kind !== 'unknown'}
              <span class={{ update: true, bad: isFailure(standing) }} transition:fold>
                {standingWords(standing, o.release)}
              </span>
              {#if bar !== null}
                <span class="part" transition:fold><Progress value={bar} /></span>
              {/if}
            {/if}
          </span>
          {#if device.readings}
            <span class="reading figures">{degrees(device.readings.temperature)}</span>
          {/if}
          <span class="chevron" aria-hidden="true">›</span>
        </a>
      {/snippet}
    </Rows>
  {/if}
</section>

<style>
  .card {
    padding: 8px 20px;
  }
  .row-link {
    padding-left: calc(10px + var(--depth) * 22px);
  }
  /* The branch from a device to the one it is below; none for the root. */
  .branch {
    width: 9px;
    margin: 0 -6px 0 -16px;
    border-top: 1px solid var(--faint);
  }
  .errors {
    font-size: 12.5px;
    color: var(--wait);
  }
  .update {
    font-size: 12.5px;
    color: var(--muted);
  }
  .update.bad {
    color: var(--bad);
  }
  .reading {
    font-size: 13.5px;
    color: var(--muted);
  }
</style>
