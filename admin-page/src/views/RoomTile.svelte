<!-- One room in the overview: its name, its temperature as it moves, what it heats to and whether its loop is open.
     The rest is on the room's own page, which the tile leads to. -->
<script lang="ts">
  import { dial } from '../lib/cycle.ts';
  import { zoneTrouble } from '../lib/attention.ts';
  import { degrees, dutyWords, heating as heats, onDuty, percent, zoneName } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import { href, itemOf } from '../lib/route.ts';
  import { clock } from '../lib/time.ts';
  import Dial from './Dial.svelte';
  import Temperature from './Temperature.svelte';

  let {
    zone,
    hand,
    rootTime,
  }: {
    zone: Zone;
    /** Whether all its loops are opened (`true`) or closed by hand, whatever it needs; `null` where they are not. */
    hand: boolean | null;
    /** The time by the root's clock; `null` while it is not known. */
    rootTime: number | null;
  } = $props();

  let item = $derived(itemOf({ view: 'room', zone: zone.zone }));
  let heating = $derived(hand ?? heats(zone));
  let duty = $derived(onDuty(zone));
  let trouble = $derived(zoneTrouble(zone));
</script>

<a
  class={{ tile: true, heating, quiet: !duty && (zone.unit === null || zone.stale) }}
  href={href({ view: 'room', zone: zone.zone })}
  data-shared="{item}/card"
>
  <span class="top">
    <span class="name" data-shared="{item}/name">{zoneName(zone)}</span>
    {#if trouble}
      <span class="dot {trouble.severity}" title={trouble.text}></span>
    {/if}
  </span>
  {#if duty}
    <span class="cycle" title={dutyWords(zone, rootTime)}>
      <span class="temp figures" data-shared="{item}/temperature">{percent(zone.share)}</span>
      <span class="ring" data-shared="{item}/dial"><Dial small {...dial(zone, rootTime)} {heating} /></span>
    </span>
  {:else if zone.unit === null}
    <span class="lacks">Not controlled yet</span>
  {:else}
    <span class="temp" data-shared="{item}/temperature"><Temperature value={zone.current} /></span>
  {/if}
  <span class="bottom">
    <span class="target">
      {#if duty}
        {#if zone.switchAt === null}duty cycle{:else}to <strong class="figures">{clock(zone.switchAt)}</strong>{/if}
      {:else if zone.target !== null}to <strong class="figures">{degrees(zone.target)}</strong>{/if}
    </span>
    <span class={{ state: true, on: heating }}>
      <span class="pulse" aria-hidden="true"></span>
      {hand !== null ? 'By hand' : heating ? 'Heating' : 'Idle'}
    </span>
  </span>
</a>

<style>
  .tile {
    position: relative;
    display: flex;
    flex-direction: column;
    height: 100%;
    padding: 14px 16px 13px;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 16px;
    box-shadow: var(--shadow);
    overflow: hidden;
    transition:
      border-color var(--slow) var(--ease),
      transform var(--quick) var(--ease),
      opacity var(--slow) var(--ease);
  }
  .tile:hover {
    transform: translateY(-2px);
  }
  /* A warm glow from the top while the loop is open. */
  .tile::before {
    content: '';
    position: absolute;
    inset: 0;
    background: radial-gradient(120% 80% at 50% -20%, color-mix(in srgb, var(--warm) 18%, transparent), transparent);
    opacity: 0;
    transition: opacity var(--slow) var(--ease);
    pointer-events: none;
  }
  .tile.heating::before {
    opacity: 1;
  }
  .tile.heating {
    border-color: color-mix(in srgb, var(--warm) 30%, var(--line));
  }
  .tile.quiet {
    opacity: 0.72;
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .name {
    font-size: 14.5px;
  }
  .temp {
    align-self: flex-start;
    margin-top: 4px;
    font-size: 36px;
    font-weight: 300;
    letter-spacing: -0.03em;
    line-height: 1.15;
  }
  .cycle {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .ring {
    width: 34px;
    height: 34px;
  }
  /* In the temperature's place, as high as it. */
  .lacks {
    margin-top: 4px;
    height: 41.4px;
    display: flex;
    align-items: center;
    font-size: 14px;
    color: var(--muted);
  }
  .bottom {
    margin-top: 2px;
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    font-size: 12.5px;
    color: var(--muted);
    white-space: nowrap;
  }
  .target strong {
    color: var(--text);
    font-weight: 600;
  }
  .state {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-weight: 600;
    transition: color var(--slow) var(--ease);
  }
  .state.on {
    color: var(--warm);
  }
  .pulse {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--faint);
    transition: background var(--slow) var(--ease);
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
      box-shadow: 0 0 0 8px transparent;
    }
  }
</style>
