<!-- One room's page: its temperature as it moves and since the page opened, what it heats to and why, its air as
     its unit reads it, and the unit itself. -->
<script lang="ts">
  import { fade } from 'svelte/transition';

  import { HEALTH_WORDS, health, zoneTrouble } from '../lib/attention.ts';
  import {
    NONE,
    degrees,
    hectopascals,
    heating as heats,
    pathWords,
    sourceWords,
    whole,
    zoneName,
  } from '../lib/format.ts';
  import type { Device, Zone } from '../lib/messages.ts';
  import { href } from '../lib/route.ts';
  import { spark } from '../lib/spark.ts';
  import { span } from '../lib/time.ts';
  import { HISTORY_MS, type Sample } from '../lib/tree.ts';
  import Temperature from './Temperature.svelte';

  let {
    zone,
    unit,
    history,
    now,
  }: { zone: Zone | undefined; unit: Device | undefined; history: readonly Sample[]; now: number } = $props();

  const W = 600;
  const H = 150;
  const clock = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' });

  let graph = $derived(zone ? spark(history, now, HISTORY_MS, W, H, zone.target) : null);
  let trouble = $derived(zone ? zoneTrouble(zone) : null);
  let heating = $derived(zone !== undefined && heats(zone));
  let since = $derived(history[0] ? Math.min(now - history[0].at, HISTORY_MS) : null);
  let low = $derived(history.length > 0 ? Math.min(...history.map((s) => s.value)) : null);
  let high = $derived(history.length > 0 ? Math.max(...history.map((s) => s.value)) : null);
</script>

<a class="back" href={href({ view: 'rooms' })}><span aria-hidden="true">‹</span> Rooms</a>

{#if zone}
  <div class="heading">
    <h1 class="page-title">{zoneName(zone)}</h1>
    <span class="mode">{zone.mode === 'auto' ? 'Auto' : 'Manual'}</span>
  </div>

  {#if trouble}
    <p class="trouble {trouble.severity}" role="status" transition:fade={{ duration: 200 }}>{trouble.text}</p>
  {/if}

  <div class="columns">
    <section class={{ card: true, now: true, heating }}>
      <div class="reading">
        <div class="temp"><Temperature value={zone.current} /></div>
        <div class="beside">
          <div class={{ state: true, on: heating }}>
            <span class="pulse" aria-hidden="true"></span>
            {heating ? 'Heating' : 'Idle'}
          </div>
          <div class="target">
            {#if zone.target !== null}
              to <strong class="figures">{degrees(zone.target)}</strong>
              {sourceWords(zone.source) ?? ''}
            {:else}
              Normally {degrees(zone.normal)}
            {/if}
          </div>
        </div>
      </div>

      {#if graph && since !== null}
        <svg class="spark" viewBox="0 0 {W} {H}" preserveAspectRatio="none" aria-hidden="true">
          {#if graph.target !== null}
            <line class="goal" x1="0" x2={W} y1={graph.target} y2={graph.target} />
          {/if}
          <path class="area" d={graph.area} />
          <path class="line" d={graph.line} />
        </svg>
        <div class="caption figures">
          <span>The last {span(since)}, since this page opened</span>
          <span>{degrees(low)} to {degrees(high)}</span>
        </div>
      {/if}
    </section>

    <div class="side">
      <section class="card">
        <div class="label">Heating</div>
        <dl class="facts">
          <div>
            <dt>Normally</dt>
            <dd class="figures">{degrees(zone.normal)}</dd>
          </div>
          <div>
            <dt>Share of time open</dt>
            <dd class="figures">{zone.unit === null ? NONE : whole(zone.duty * 100, '%')}</dd>
          </div>
          {#if zone.hold}
            <div class="wide">
              <dt>Held</dt>
              <dd>until {clock.format(zone.hold.until)}, then {degrees(zone.hold.then)}</dd>
            </div>
          {:else if zone.next}
            <div class="wide">
              <dt>Next change</dt>
              <dd>{degrees(zone.next.setpoint)} at {clock.format(zone.next.at)}</dd>
            </div>
          {/if}
          {#if zone.condensationFloor !== null}
            <div class="wide">
              <dt>Condensation guard</dt>
              <dd>not below {degrees(zone.condensationFloor)}</dd>
            </div>
          {/if}
        </dl>
      </section>

      <section class="card">
        <div class="label">Air</div>
        <dl class="facts">
          <div>
            <dt>Humidity</dt>
            <dd class="figures">{whole(zone.humidity, '%')}</dd>
          </div>
          <div>
            <dt>CO₂</dt>
            <dd class="figures">{whole(unit?.readings?.co2 ?? null, 'ppm')}</dd>
          </div>
          <div>
            <dt>Pressure</dt>
            <dd class="figures">{hectopascals(unit?.readings?.pressure ?? null)}</dd>
          </div>
          <div>
            <dt>Light</dt>
            <dd class="figures">{whole(unit?.readings?.lux ?? null, 'lx')}</dd>
          </div>
        </dl>
      </section>

      <section class="card unit">
        <div class="label">Room unit</div>
        {#if unit}
          <a class="row-link" href={href({ view: 'device', path: unit.path })}>
            <span class="dot {health(unit)}" aria-hidden="true"></span>
            <span class="what">
              <span class="name">{HEALTH_WORDS[health(unit)]}</span>
              <span class="sub">{pathWords(unit.path)}{unit.firmware ? ` · ${unit.firmware}` : ''}</span>
            </span>
            <span class="chevron" aria-hidden="true">›</span>
          </a>
        {:else if zone.unit !== null}
          <p class="empty">On {pathWords(zone.unit)}: not found there.</p>
        {:else}
          <p class="empty">None yet.</p>
        {/if}
      </section>
    </div>
  </div>
{:else}
  <h1 class="page-title">No such room</h1>
  <p class="empty">This zone is not in use.</p>
{/if}

<style>
  .heading {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .mode {
    margin-top: 8px;
    padding: 2px 10px;
    font-size: 12px;
    font-weight: 600;
    color: var(--muted);
    border: 1px solid var(--line);
    border-radius: 999px;
  }
  .trouble {
    margin: 0;
    padding: 10px 14px;
    color: var(--wait);
    background: color-mix(in srgb, var(--wait) 10%, transparent);
    border-radius: var(--radius-small);
  }
  .trouble.bad {
    color: var(--bad);
    background: color-mix(in srgb, var(--bad) 10%, transparent);
  }
  .trouble.note {
    color: var(--muted);
    background: var(--surface-2);
  }
  .columns {
    display: grid;
    grid-template-columns: minmax(0, 3fr) minmax(0, 2fr);
    gap: 18px;
    align-items: start;
  }
  @media (width < 820px) {
    .columns {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: 18px;
  }
  .now {
    position: relative;
    overflow: hidden;
    transition: border-color 0.8s var(--ease);
  }
  .now::before {
    content: '';
    position: absolute;
    inset: 0;
    background: radial-gradient(120% 70% at 50% -20%, color-mix(in srgb, var(--warm) 14%, transparent), transparent);
    opacity: 0;
    transition: opacity 0.8s var(--ease);
    pointer-events: none;
  }
  .now.heating::before {
    opacity: 1;
  }
  .now.heating {
    border-color: color-mix(in srgb, var(--warm) 30%, var(--line));
  }
  .reading {
    display: flex;
    align-items: flex-end;
    flex-wrap: wrap;
    gap: 6px 22px;
  }
  .temp {
    font-size: clamp(56px, 12vw, 76px);
    font-weight: 300;
    letter-spacing: -0.035em;
    line-height: 1;
  }
  .beside {
    padding-bottom: 8px;
  }
  .state {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 600;
    color: var(--muted);
    transition: color 0.6s;
  }
  .state.on {
    color: var(--warm);
  }
  .pulse {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--faint);
    transition: background 0.6s;
  }
  .on .pulse {
    background: var(--warm);
    animation: pulse 2.4s var(--ease) infinite;
  }
  @keyframes pulse {
    0% {
      box-shadow: 0 0 0 0 color-mix(in srgb, var(--warm) 55%, transparent);
    }
    70%,
    100% {
      box-shadow: 0 0 0 9px transparent;
    }
  }
  .target {
    color: var(--muted);
  }
  .target strong {
    color: var(--text);
    font-weight: 600;
  }
  .spark {
    display: block;
    width: 100%;
    height: 150px;
    margin-top: 20px;
    overflow: visible;
  }
  .line {
    fill: none;
    stroke: var(--warm);
    stroke-width: 2;
    stroke-linejoin: round;
    vector-effect: non-scaling-stroke;
  }
  .area {
    fill: color-mix(in srgb, var(--warm) 10%, transparent);
  }
  .goal {
    stroke: var(--faint);
    stroke-width: 1;
    stroke-dasharray: 3 4;
    vector-effect: non-scaling-stroke;
  }
  .caption {
    margin-top: 10px;
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 2px 12px;
    font-size: 12.5px;
    color: var(--muted);
  }
  .wide {
    grid-column: 1 / -1;
  }
  .unit .row-link {
    margin-top: 6px;
    margin-bottom: -8px;
  }
</style>
