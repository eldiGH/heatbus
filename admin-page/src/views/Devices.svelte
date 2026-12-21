<!-- The devices the root holds, as a tree: each with whether it answers, its firmware and errors, and where its
     update stands while it does not run the release, leading to its own page. -->
<script lang="ts">
  import { flip } from 'svelte/animate';
  import { fade } from 'svelte/transition';

  import { HEALTH_WORDS, health } from '../lib/attention.ts';
  import { degrees, deviceName, errorWords, pathWords } from '../lib/format.ts';
  import type { House } from '../lib/tree.ts';
  import { href } from '../lib/route.ts';
  import { ordered, zoneOf } from '../lib/tree.ts';
  import { progress, release, standing, standingWords } from '../lib/updates.ts';
  import Progress from './Progress.svelte';

  let { house, now }: { house: House; now: number } = $props();

  let rows = $derived(
    ordered(house.devices).map((row) => {
      const update = standing(house, row.device);
      return { ...row, update, bar: progress(update, house.trials.get(row.device.path), now) };
    }),
  );
  let silent = $derived(rows.filter(({ device }) => device.stale).length);
  let to = $derived(release(house));
</script>

<div class="page-heading">
  <h1 class="page-title">Devices</h1>
  {#if rows.length > 0}
    <span class="summary figures" in:fade>
      {silent === 0 ? `All ${rows.length} answer` : `${silent} of ${rows.length} silent`}
    </span>
  {/if}
</div>

<section class="card">
  {#if rows.length === 0}
    <p class="empty">None yet.</p>
  {:else}
    <ul class="rows">
      {#each rows as { device, depth, update, bar } (device.path)}
        <li
          style:--depth={depth}
          animate:flip={{ duration: 300 }}
          in:fade={{ duration: 250 }}
          out:fade={{ duration: 200 }}
        >
          <a class="row-link" href={href({ view: 'device', path: device.path })}>
            <span class={{ branch: depth > 0 }} aria-hidden="true"></span>
            <span class="dot {health(device)}" title={HEALTH_WORDS[health(device)]}></span>
            <span class="what">
              <span class="name">{deviceName(device, zoneOf(house.zones, device.path))}</span>
              <span class="sub">
                {pathWords(device.path)}
                {#if device.firmware}· {device.firmware}{/if}
                {#if device.stale}· does not answer{/if}
              </span>
              {#if device.errors.length > 0}
                <span class="errors">{errorWords(device.errors)}</span>
              {/if}
              {#if update.kind !== 'current' && update.kind !== 'unknown'}
                <span class={{ update: true, bad: update.kind === 'failed' || update.kind === 'back' }}>
                  {standingWords(update, to)}
                </span>
                {#if bar !== null}
                  <Progress value={bar} />
                {/if}
              {/if}
            </span>
            {#if device.readings}
              <span class="reading figures">{degrees(device.readings.temperature)}</span>
            {/if}
            <span class="chevron" aria-hidden="true">›</span>
          </a>
        </li>
      {/each}
    </ul>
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
