<!-- The devices the root holds, as a tree: each with whether it answers, its firmware and errors,
     and a room unit's readings. -->
<script lang="ts">
  import { flip } from 'svelte/animate';
  import { fade } from 'svelte/transition';

  import { deviceName, degrees, pathWords, whole } from '../lib/format.ts';
  import type { Device, Zone } from '../lib/messages.ts';
  import { ordered, zoneOf } from '../lib/tree.ts';

  let { devices, zones }: { devices: ReadonlyMap<string, Device>; zones: ReadonlyMap<number, Zone> } = $props();

  let rows = $derived(ordered(devices));

  type Health = 'ok' | 'errors' | 'stale';
  const TITLES: Record<Health, string> = { ok: 'Answers', errors: 'Errors', stale: 'Does not answer' };

  /** How a device is: answering, with errors, or silent. */
  function health(device: Device): Health {
    if (device.stale) return 'stale';
    return device.errors.length > 0 ? 'errors' : 'ok';
  }
</script>

<section class="card">
  <div class="label">Devices</div>
  {#if rows.length === 0}
    <p class="empty">None yet.</p>
  {:else}
    <ul>
      {#each rows as { device, depth } (device.path)}
        <li
          class={{ top: depth === 0 }}
          style:--depth={depth}
          animate:flip={{ duration: 300 }}
          in:fade={{ duration: 250 }}
          out:fade={{ duration: 200 }}
        >
          <span class="dot {health(device)}" title={TITLES[health(device)]}></span>
          <div class="what">
            <div class="name">{deviceName(device, zoneOf(zones, device.path))}</div>
            <div class="sub">
              {pathWords(device.path)}
              {#if device.firmware}· {device.firmware}{/if}
              {#if device.stale}· does not answer{/if}
            </div>
            {#if device.errors.length > 0}
              <div class="errors">{device.errors.join(', ').replaceAll('_', ' ')}</div>
            {/if}
          </div>
          {#if device.readings}
            <div class="readings figures">
              <span>{degrees(device.readings.temperature)}</span>
              <span>{whole(device.readings.humidity, '%')}</span>
              <span>{whole(device.readings.co2, 'ppm')}</span>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .card {
    padding: 22px 24px;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
  }
  .label {
    font-size: 12px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .empty {
    margin: 12px 0 0;
    color: var(--muted);
  }
  ul {
    margin: 10px 0 0;
    padding: 0;
    list-style: none;
  }
  li {
    position: relative;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 0 10px calc(var(--depth) * 22px);
    border-top: 1px solid var(--line);
  }
  li:first-child {
    border-top: 0;
  }
  /* The branch from a device to the one it is below; none for the root. */
  .top .dot::before {
    display: none;
  }
  .dot {
    position: relative;
    flex: none;
    width: 9px;
    height: 9px;
    border-radius: 50%;
    transition: background 0.5s;
  }
  .dot::before {
    content: '';
    position: absolute;
    right: 13px;
    top: 4px;
    width: 9px;
    border-top: 1px solid var(--line);
  }
  .dot.ok {
    background: var(--ok);
  }
  .dot.errors {
    background: var(--wait);
  }
  .dot.stale {
    background: var(--faint);
  }
  .what {
    min-width: 0;
    flex: 1;
  }
  .name {
    font-weight: 580;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sub {
    font-size: 12.5px;
    color: var(--muted);
  }
  .errors {
    font-size: 12.5px;
    color: var(--wait);
  }
  .readings {
    display: flex;
    gap: 14px;
    font-size: 13px;
    color: var(--muted);
    white-space: nowrap;
  }
  @media (width < 560px) {
    .readings span:nth-child(n + 2) {
      display: none;
    }
  }
</style>
