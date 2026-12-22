<!-- One device's page: whether it answers, or for how long it has not, its firmware and errors; a room unit's room
     and readings, each with when it last changed; a coordinator's manifold and its
     ports; the root's clock. -->
<script lang="ts">
  import type { Command, Outcome } from '../lib/control.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import { NONE, degrees, hectopascals, deviceName, errorWords, pathWords, whole, zoneName } from '../lib/format.ts';
  import { ageWords, measuredWords, silentWords } from '../lib/fresh.ts';
  import type { View } from '../lib/link.ts';
  import { href, itemOf } from '../lib/route.ts';
  import { drift, rootNow } from '../lib/time.ts';
  import { hops, parent, zoneOf } from '../lib/tree.ts';
  import { isFailure, progress, release, standing, standingWords } from '../lib/updates.ts';

  import Manifold from './Manifold.svelte';
  import NewRoom from './NewRoom.svelte';
  import Ports from './Ports.svelte';
  import Progress from './Progress.svelte';
  import { fold } from './moves.ts';

  let {
    path,
    view,
    now,
    live,
    ask,
    drafts,
  }: {
    path: string;
    view: View;
    now: number;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  const time = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const date = new Intl.DateTimeFormat(undefined, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });

  let device = $derived(view.house.devices.get(path));
  let zone = $derived(zoneOf(view.house.zones, path));
  let rootTime = $derived(rootNow(view.clock, now));
  let off = $derived(drift(view.clock));
  /** The coordinator whose port it is on, for a room unit. */
  let above = $derived(device?.kind === 'room_unit' ? view.house.devices.get(parent(path) ?? '') : undefined);
  let marks = $derived(view.house.marks.get(path));
  /** Where its update stands. */
  let update = $derived(device && standing(view.house, device));
  let bar = $derived(update ? progress(update, view.house.trials.get(path), now) : null);
  /** Whether it has any reading: a unit with no sensor measures nothing. */
  let measures = $derived(Object.values(device?.readings ?? {}).some((value) => value !== null));

  const DAY_MS = 24 * 3_600_000;
  const day = new Intl.DateTimeFormat(undefined, {
    day: 'numeric',
    month: 'short',
    hour: '2-digit',
    minute: '2-digit',
  });
  /** When the device was last read: the time, with its day where that is not within the last one. */
  function answered(since: number): string {
    return (rootTime !== null && rootTime - since < DAY_MS ? time : day).format(since);
  }
</script>

{#snippet reading(label: string, value: string, name: string)}
  <div>
    <dt>{label}</dt>
    <dd class="figures">{value}</dd>
    {#if ageWords(marks?.[name], now)}<dd class="age">{ageWords(marks?.[name], now)}</dd>{/if}
  </div>
{/snippet}

<a class="back" href={href({ view: 'devices' })}><span aria-hidden="true">‹</span> Devices</a>

{#if device}
  <div>
    <h1 class="page-title" data-shared="{itemOf({ view: 'device', path })}/name">{deviceName(device, zone)}</h1>
    <p class="sub">{zone ? 'Room unit · ' : ''}{pathWords(device.path)}</p>
  </div>

  <div class="cards">
    <section class="card" data-shared="{itemOf({ view: 'device', path })}/card">
      <div class="label">State</div>
      <dl class="facts">
        <div>
          <dt>Link</dt>
          <dd class="health">
            <span class="dot {device.stale ? 'stale' : 'ok'}" aria-hidden="true"></span>
            {device.stale ? silentWords(device.since, rootTime) : 'Answers'}
          </dd>
          {#if device.stale && device.since !== null}
            <dd class="age">Last read at {answered(device.since)}</dd>
          {/if}
        </div>
        <div>
          <dt>Firmware</dt>
          <dd class="figures">{device.firmware ?? NONE}</dd>
        </div>
        {#if update && update.kind !== 'current' && update.kind !== 'unknown'}
          <div class="wide" transition:fold>
            <dt>Update</dt>
            <dd class={{ errors: isFailure(update) }}>
              {standingWords(update, release(view.house))}
              {#if bar !== null}
                <span class="part" transition:fold><Progress value={bar} /></span>
              {/if}
            </dd>
          </div>
        {/if}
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
            <p class="note" transition:fold>Its clock is {off}.</p>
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
          <NewRoom unit={device.path} house={view.house} {live} {ask} />
        {/if}
      </section>

      {#if above}
        <section class="card">
          <div class="label">Its coordinator</div>
          <a class="row-link" href={href({ view: 'device', path: above.path })}>
            <span class="what">
              <span class="name">{deviceName(above, undefined)}</span>
              <span class="sub">On its port {hops(path)?.at(-1)}</span>
            </span>
            <span class="chevron" aria-hidden="true">›</span>
          </a>
        </section>
      {/if}

      <section class="card">
        <div class="label">Readings</div>
        <dl class="facts">
          {@render reading('Temperature', degrees(device.readings?.temperature ?? null), 'temperature')}
          {@render reading('Humidity', whole(device.readings?.humidity ?? null, '%'), 'humidity')}
          {@render reading('CO₂', whole(device.readings?.co2 ?? null, 'ppm'), 'co2')}
          {@render reading('Pressure', hectopascals(device.readings?.pressure ?? null), 'pressure')}
          {@render reading('Light', whole(device.readings?.lux ?? null, 'lx'), 'lux')}
        </dl>
        {#if measures}<p class="sub measured">{measuredWords(device.path)}</p>{/if}
      </section>
    {:else}
      {#key path}
        {#if device.channels}
          <Manifold
            {path}
            channels={device.channels}
            house={view.house}
            stale={device.stale}
            {rootTime}
            {live}
            {drafts}
          />
        {/if}
        <Ports {path} house={view.house} stale={device.stale} {live} {drafts} />
      {/key}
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
  .measured {
    margin-top: 14px;
  }
  .card > .row-link:last-child {
    margin-bottom: -10px;
  }
  .card > .row-link {
    margin-top: 6px;
  }
</style>
