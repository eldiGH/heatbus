<!-- One device's page. A coordinator's: its name (`Naming.svelte`), whether it answers, or for how long it has not, its firmware and errors, its
     past and its restart, its manifold and its ports; the root's clock. A room unit's: how it is (`Unit.svelte`), its
     sensors (`Sensors.svelte`), and its room, or the way into one where it has none. -->
<script lang="ts">
  import type { Command, Outcome } from '../lib/control.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import { NONE, degrees, deviceName, errorWords, pathWords, zoneName } from '../lib/format.ts';
  import { silentWords } from '../lib/fresh.ts';
  import type { View } from '../lib/link.ts';
  import { href, itemOf } from '../lib/route.ts';
  import { drift, rootNow } from '../lib/time.ts';
  import { zoneOf } from '../lib/tree.ts';
  import { isFailure, release, standing, standingWords, updateOf } from '../lib/updates.ts';

  import Manifold from './Manifold.svelte';
  import Naming from './Naming.svelte';
  import NewRoom from './NewRoom.svelte';
  import Past from './Past.svelte';
  import Ports from './Ports.svelte';
  import Progress from './Progress.svelte';
  import Restart from './Restart.svelte';
  import Sensors from './Sensors.svelte';
  import Unit from './Unit.svelte';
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
  /** Where its update stands. */
  let update = $derived(device && standing(view.house, device));
  let going = $derived(update && updateOf(view.house, path, update, now));
  let bar = $derived(going?.bar ?? null);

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

<a class="back" href={href({ view: 'devices' })}><span aria-hidden="true">‹</span> Devices</a>

{#if device}
  <div>
    <h1 class="page-title" data-shared="{itemOf({ view: 'device', path })}/name">
      {deviceName(device, zone)}{zone ? '’s room unit' : ''}
    </h1>
    <p class="sub">{pathWords(device.path)}</p>
  </div>

  {#if device.kind === 'room_unit' && !zone}
    <p class="trouble" role="status" transition:fold>In no room yet: nothing heats by it. Choose its room below.</p>
  {/if}

  <div class="cards">
    {#if device.kind === 'coordinator'}
      <section
        class={{ card: true, alone: device.path !== 'root' }}
        data-shared="{itemOf({ view: 'device', path })}/card"
      >
        <div class="label">State</div>
        {#key path}
          <Naming {device} {live} {ask} />
        {/key}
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
              <dd class={{ figures: true, errors: isFailure(update) }}>
                {standingWords(update, release(view.house))}
                {#if going?.pace}<span class="age">{going.pace}</span>{/if}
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
          <Past {device} {rootTime} />
        </dl>
        {#key path}
          <Restart {device} {live} {ask} />
        {/key}
      </section>
    {/if}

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
      {#key path}
        <Unit unit={device} house={view.house} {now} {rootTime} {live} {ask} />
        <Sensors unit={device} {live} {drafts} />
      {/key}
      <section class="card">
        <div class="label">Its room</div>
        {#if zone}
          <a class="row-link" href={href({ view: 'room', zone: zone.zone })} transition:fold>
            <span class="what">
              <span class="name">{zoneName(zone)}</span>
              <span class="sub">Heats to {degrees(zone.target)}</span>
            </span>
            <span class="chevron" aria-hidden="true">›</span>
          </a>
        {/if}
        <NewRoom unit={device.path} current={zone} house={view.house} {live} {ask} />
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
            {ask}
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
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 18px;
  }
  /* A coordinator's state beside the root's clock; alone, it takes the row. */
  .alone {
    grid-column: 1 / -1;
  }
  @media (max-width: 700px) {
    .cards {
      grid-template-columns: minmax(0, 1fr);
    }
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
  .trouble {
    margin: 0;
    padding: 10px 14px;
    color: var(--wait);
    background: color-mix(in srgb, var(--wait) 10%, transparent);
    border-radius: var(--radius-small);
  }
  .card > .row-link {
    margin-top: 6px;
  }
</style>
