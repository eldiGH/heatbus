<!-- One device's page: whether it answers, its firmware and errors; a room unit's room and readings; a
     coordinator's ports and the rooms it regulates; the root's clock. -->
<script lang="ts">
  import { fade } from 'svelte/transition';

  import { HEALTH_WORDS, health } from '../lib/attention.ts';
  import {
    NONE,
    degrees,
    hectopascals,
    heating as heats,
    deviceName,
    errorWords,
    pathWords,
    whole,
    zoneName,
  } from '../lib/format.ts';
  import type { View } from '../lib/link.ts';
  import { href } from '../lib/route.ts';
  import { drift, rootNow } from '../lib/time.ts';
  import { below, hops, parent, zoneOf, zonesInOrder } from '../lib/tree.ts';

  let { path, view, now }: { path: string; view: View; now: number } = $props();

  const time = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const date = new Intl.DateTimeFormat(undefined, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });

  let device = $derived(view.house.devices.get(path));
  let zone = $derived(zoneOf(view.house.zones, path));
  let ports = $derived(below(view.house.devices, path));
  let rooms = $derived(zonesInOrder(view.house.zones).filter((z) => z.unit !== null && parent(z.unit) === path));
  let rootTime = $derived(rootNow(view.clock, now));
  let off = $derived(drift(view.clock));
</script>

<a class="back" href={href({ view: 'devices' })}><span aria-hidden="true">‹</span> Devices</a>

{#if device}
  <div>
    <h1 class="page-title">{deviceName(device, zone)}</h1>
    <p class="sub">{zone ? 'Room unit · ' : ''}{pathWords(device.path)}</p>
  </div>

  <div class="cards">
    <section class="card">
      <div class="label">State</div>
      <dl class="facts">
        <div>
          <dt>Link</dt>
          <dd class="health">
            <span class="dot {device.stale ? 'stale' : 'ok'}" aria-hidden="true"></span>
            {device.stale ? 'Does not answer' : 'Answers'}
          </dd>
        </div>
        <div>
          <dt>Firmware</dt>
          <dd class="figures">{device.firmware ?? NONE}</dd>
        </div>
        <div class="wide">
          <dt>Errors</dt>
          <dd class={{ errors: device.errors.length > 0 }}>
            {device.errors.length > 0 ? errorWords(device.errors) : 'None'}
          </dd>
        </div>
      </dl>
    </section>

    {#if device.path === 'root'}
      <section class="card">
        <div class="label">Its clock</div>
        {#if rootTime !== null}
          <div class="time figures">{time.format(rootTime)}</div>
          <div class="sub">{date.format(rootTime)}</div>
          {#if off}
            <p class="note" transition:fade>Its clock is {off}.</p>
          {/if}
        {:else}
          <div class="time unset">--:--:--</div>
          <div class="sub">{view.clock ? 'Not set yet.' : ' '}</div>
        {/if}
      </section>
    {/if}

    {#if device.kind === 'room_unit'}
      <section class="card">
        <div class="label">Its room</div>
        {#if zone}
          <a class="row-link" href={href({ view: 'room', zone: zone.zone })}>
            <span class="what">
              <span class="name">{zoneName(zone)}</span>
              <span class="sub">{zone.mode === 'auto' ? 'Auto' : 'Manual'}, to {degrees(zone.target)}</span>
            </span>
            <span class="chevron" aria-hidden="true">›</span>
          </a>
        {:else}
          <p class="empty">In no room yet.</p>
        {/if}
      </section>

      <section class="card">
        <div class="label">Readings</div>
        <dl class="facts">
          <div>
            <dt>Temperature</dt>
            <dd class="figures">{degrees(device.readings?.temperature ?? null)}</dd>
          </div>
          <div>
            <dt>Humidity</dt>
            <dd class="figures">{whole(device.readings?.humidity ?? null, '%')}</dd>
          </div>
          <div>
            <dt>CO₂</dt>
            <dd class="figures">{whole(device.readings?.co2 ?? null, 'ppm')}</dd>
          </div>
          <div>
            <dt>Pressure</dt>
            <dd class="figures">{hectopascals(device.readings?.pressure ?? null)}</dd>
          </div>
          <div>
            <dt>Light</dt>
            <dd class="figures">{whole(device.readings?.lux ?? null, 'lx')}</dd>
          </div>
        </dl>
      </section>
    {:else}
      <section class="card list">
        <div class="label">On its ports</div>
        {#each ports as other (other.path)}
          <a class="row-link" href={href({ view: 'device', path: other.path })}>
            <span class="dot {health(other)}" title={HEALTH_WORDS[health(other)]}></span>
            <span class="what">
              <span class="name">{deviceName(other, zoneOf(view.house.zones, other.path))}</span>
              <span class="sub">
                port {hops(other.path)?.at(-1) ?? NONE}{other.firmware ? ` · ${other.firmware}` : ''}
              </span>
            </span>
            <span class="chevron" aria-hidden="true">›</span>
          </a>
        {:else}
          <p class="empty">Nothing found.</p>
        {/each}
      </section>

      <section class="card list">
        <div class="label">Rooms it regulates</div>
        {#each rooms as room (room.zone)}
          <a class="row-link" href={href({ view: 'room', zone: room.zone })}>
            <span class="what">
              <span class="name">{zoneName(room)}</span>
              <span class="sub">
                {degrees(room.current)}{room.target === null ? '' : `, to ${degrees(room.target)}`}
                · {heats(room) ? 'heating' : 'idle'}
              </span>
            </span>
            <span class="chevron" aria-hidden="true">›</span>
          </a>
        {:else}
          <p class="empty">None.</p>
        {/each}
      </section>
    {/if}
  </div>
{:else}
  <h1 class="page-title">No such device</h1>
  <p class="empty">The root holds no device on {pathWords(path)}.</p>
{/if}

<style>
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 320px), 1fr));
    gap: 18px;
    align-items: start;
  }
  .wide {
    grid-column: 1 / -1;
  }
  .health {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .errors {
    color: var(--wait);
  }
  .time {
    margin-top: 10px;
    font-size: 40px;
    font-weight: 300;
    letter-spacing: -0.03em;
    line-height: 1.1;
  }
  .time.unset {
    color: var(--faint);
  }
  .note {
    margin: 12px 0 0;
    padding: 8px 12px;
    font-size: 13px;
    color: var(--wait);
    background: color-mix(in srgb, var(--wait) 10%, transparent);
    border-radius: 8px;
  }
  .list .label {
    margin-bottom: 6px;
  }
  .list .row-link:last-child,
  .card > .row-link:last-child {
    margin-bottom: -10px;
  }
  .card > .row-link {
    margin-top: 6px;
  }
</style>
