<!-- One device's page: whether it answers, or for how long it has not, its firmware and errors; a room unit's room
     and readings, each with when it last changed; a coordinator's actuator channels, its ports and the rooms it
     regulates, and its own settings; the root's clock. -->
<script lang="ts">
  import { HEALTH_WORDS, health } from '../lib/attention.ts';
  import type { Command, Outcome } from '../lib/control.ts';
  import type { Drafts } from '../lib/drafts.ts';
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
  import { ageWords, measuredWords, silentWords } from '../lib/fresh.ts';
  import type { View } from '../lib/link.ts';
  import type { Device as Shown, Zone } from '../lib/messages.ts';
  import { href, itemOf } from '../lib/route.ts';
  import { drift, rootNow } from '../lib/time.ts';
  import { below, hops, parent, zoneOf, zonesInOrder } from '../lib/tree.ts';
  import { isFailure, progress, release, standing, standingWords } from '../lib/updates.ts';

  import Board from './Board.svelte';
  import Channels from './Channels.svelte';
  import NewRoom from './NewRoom.svelte';
  import Progress from './Progress.svelte';
  import { fold } from './moves.ts';
  import Rows from './Rows.svelte';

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
  /** Its board's own settings, a coordinator's whose firmware takes them. */
  let board = $derived(view.house.boards.get(path));
  let ports = $derived(below(view.house.devices, path));
  let rooms = $derived(zonesInOrder(view.house.zones).filter((z) => z.unit !== null && parent(z.unit) === path));
  let rootTime = $derived(rootNow(view.clock, now));
  let off = $derived(drift(view.clock));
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
      {#if device.channels}
        <Channels channels={device.channels} zones={view.house.zones} stale={device.stale} />
      {/if}
      <section class="card list">
        <div class="label">On its ports</div>
        <Rows items={ports} key={(other: Shown) => other.path}>
          {#snippet row(other: Shown)}
            <a
              class="row-link"
              href={href({ view: 'device', path: other.path })}
              data-shared="{itemOf({ view: 'device', path: other.path })}/card"
            >
              <span class="dot {health(other)}" title={HEALTH_WORDS[health(other)]}></span>
              <span class="what">
                <span class="name" data-shared="{itemOf({ view: 'device', path: other.path })}/name">
                  {deviceName(other, zoneOf(view.house.zones, other.path))}
                </span>
                <span class="sub">
                  port {hops(other.path)?.at(-1) ?? NONE}{other.firmware ? ` · ${other.firmware}` : ''}
                </span>
              </span>
              <span class="chevron" aria-hidden="true">›</span>
            </a>
          {/snippet}
        </Rows>
        {#if ports.length === 0}
          <p class="empty" transition:fold>Nothing found.</p>
        {/if}
      </section>

      <section class="card list">
        <div class="label">Rooms it regulates</div>
        <Rows items={rooms} key={(room: Zone) => String(room.zone)}>
          {#snippet row(room: Zone)}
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
          {/snippet}
        </Rows>
        {#if rooms.length === 0}
          <p class="empty" transition:fold>None.</p>
        {/if}
      </section>

      {#if board && board.minOpen !== null}
        {#key path}
          <Board {board} house={view.house} stale={device.stale} {live} {drafts} />
        {/key}
      {/if}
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
  .list .label {
    margin-bottom: 6px;
  }
  .list > :global(.rows),
  .card > .row-link:last-child {
    margin-bottom: -10px;
  }
  .card > .row-link {
    margin-top: 6px;
  }
</style>
