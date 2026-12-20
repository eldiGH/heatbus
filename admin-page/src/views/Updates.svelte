<!-- Which firmware every device runs, against the root's: a parent updates a device whose version differs from
     its own (§12.7), so one that differs is waiting for its turn or failed the image. The rollout as it goes and
     the upload join this view (docs/notes/admin-page.md). -->
<script lang="ts">
  import { fade } from 'svelte/transition';

  import { deviceName, pathWords } from '../lib/format.ts';
  import { href } from '../lib/route.ts';
  import { type House, ordered, zoneOf } from '../lib/tree.ts';

  let { house }: { house: House } = $props();

  let rows = $derived(ordered(house.devices));
  let release = $derived(house.devices.get('root')?.firmware ?? null);
  let behind = $derived(rows.filter(({ device }) => device.firmware !== release).length);
</script>

<div class="page-heading">
  <h1 class="page-title">Updates</h1>
  {#if release !== null}
    <span class="summary figures" in:fade>
      {behind === 0
        ? `Every device runs ${release}`
        : `${behind} of ${rows.length} ${behind === 1 ? 'does' : 'do'} not run ${release}`}
    </span>
  {/if}
</div>

<section class="card">
  {#if rows.length === 0}
    <p class="empty">No device yet.</p>
  {:else}
    <ul class="rows">
      {#each rows as { device, depth } (device.path)}
        <li style:--depth={depth}>
          <a class="row-link" href={href({ view: 'device', path: device.path })}>
            <span class="what">
              <span class="name">{deviceName(device, zoneOf(house.zones, device.path))}</span>
              <span class="sub">{pathWords(device.path)}</span>
            </span>
            <span class={{ version: true, figures: true, differs: device.firmware !== release }}>
              {device.firmware ?? (device.stale ? 'does not answer' : 'not read yet')}
            </span>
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
  .version {
    font-weight: 550;
    white-space: nowrap;
  }
  .version.differs {
    color: var(--wait);
  }
</style>
