<!-- One zone as the feed shows it: its room's temperature as it moves, what it is heated to and why,
     whether its loop is open, and its temperatures since the page opened. -->
<script lang="ts">
  import { cubicOut } from 'svelte/easing';
  import { Tween } from 'svelte/motion';
  import { fade } from 'svelte/transition';

  import { NONE, degrees, heating as heats, sourceWords, whole, zoneTrouble } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import { spark } from '../lib/spark.ts';
  import { HISTORY_MS, type Sample } from '../lib/tree.ts';

  let { zone, history, now }: { zone: Zone; history: readonly Sample[]; now: number } = $props();

  const W = 260;
  const H = 56;

  // The temperature shown, moving to each new reading; one that comes back after none moves from where the last
  // stood, and the first is shown as it is.
  const shown = new Tween(0, { duration: 900, easing: cubicOut });
  let shownOnce = false;
  $effect(() => {
    const current = zone.current;
    if (current === null) return;
    void shown.set(current, shownOnce ? undefined : { duration: 0 });
    shownOnce = true;
  });
  let graph = $derived(spark(history, now, HISTORY_MS, W, H, zone.target));
  let trouble = $derived(zoneTrouble(zone));
  let source = $derived(sourceWords(zone.source));
  let heating = $derived(heats(zone));
  const clock = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' });
</script>

<article class={{ card: true, heating, quiet: zone.unit === null || zone.stale }}>
  <header>
    <div class="name">{zone.name ?? `Zone ${String(zone.zone + 1)}`}</div>
    <span class="mode">{zone.mode === 'auto' ? 'Auto' : 'Manual'}</span>
  </header>

  <div class="now">
    <div class="temp figures">
      {#if zone.current === null}
        <span class="none">{NONE}</span>
      {:else}
        {shown.current.toFixed(1)}<span class="deg">°</span>
      {/if}
    </div>
    <div class={{ state: true, on: heating }}>
      <span class="dot" aria-hidden="true"></span>
      {heating ? 'Heating' : 'Idle'}
    </div>
  </div>

  <div class="target">
    {#if zone.target !== null}
      to <strong class="figures">{degrees(zone.target)}</strong>
      {#if source}<span class="muted">{source}</span>{/if}
    {:else}
      <span class="muted">Manual setpoint {degrees(zone.normal)}</span>
    {/if}
  </div>

  <svg class="spark" viewBox="0 0 {W} {H}" preserveAspectRatio="none" aria-hidden="true">
    {#if graph}
      {#if graph.target !== null}
        <line class="goal" x1="0" x2={W} y1={graph.target} y2={graph.target} />
      {/if}
      <path class="area" d={graph.area} />
      <path class="line" d={graph.line} />
    {/if}
  </svg>

  <dl>
    <div>
      <dt>Humidity</dt>
      <dd class="figures">{whole(zone.humidity, '%')}</dd>
    </div>
    <div>
      <dt>Open</dt>
      <dd class="figures">{zone.unit === null ? NONE : whole(zone.duty * 100, '%')}</dd>
    </div>
    {#if zone.hold}
      <div class="wide">
        <dt>Held</dt>
        <dd>until {clock.format(zone.hold.until)}, then {degrees(zone.hold.then)}</dd>
      </div>
    {:else if zone.next}
      <div class="wide">
        <dt>Next</dt>
        <dd>{degrees(zone.next.setpoint)} at {clock.format(zone.next.at)}</dd>
      </div>
    {/if}
  </dl>

  {#if trouble}
    <p class="trouble" transition:fade={{ duration: 200 }}>{trouble}</p>
  {/if}
</article>

<style>
  .card {
    position: relative;
    display: flex;
    flex-direction: column;
    padding: 20px 22px 18px;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
    overflow: hidden;
    transition:
      border-color 0.8s var(--ease),
      box-shadow 0.8s var(--ease),
      opacity 0.6s;
  }
  /* A warm glow from the top while the loop is open. */
  .card::before {
    content: '';
    position: absolute;
    inset: 0;
    background: radial-gradient(120% 70% at 50% -20%, color-mix(in srgb, var(--warm) 16%, transparent), transparent);
    opacity: 0;
    transition: opacity 0.8s var(--ease);
    pointer-events: none;
  }
  .card.heating::before {
    opacity: 1;
  }
  .card.heating {
    border-color: color-mix(in srgb, var(--warm) 30%, var(--line));
  }
  .card.quiet {
    opacity: 0.7;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }
  .name {
    font-size: 16px;
    font-weight: 620;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mode {
    flex: none;
    padding: 2px 9px;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--muted);
    border: 1px solid var(--line);
    border-radius: 999px;
  }
  .now {
    margin-top: 10px;
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 10px;
  }
  .temp {
    font-size: 46px;
    font-weight: 300;
    letter-spacing: -0.03em;
    line-height: 1;
  }
  .deg {
    font-weight: 250;
    color: var(--muted);
  }
  .none {
    color: var(--faint);
  }
  .state {
    display: flex;
    align-items: center;
    gap: 7px;
    margin-bottom: 4px;
    font-size: 13px;
    font-weight: 600;
    color: var(--muted);
    transition: color 0.6s;
  }
  .state.on {
    color: var(--warm);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--faint);
    transition: background 0.6s;
  }
  .on .dot {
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
    margin-top: 6px;
    font-size: 13.5px;
    color: var(--muted);
  }
  .target strong {
    color: var(--text);
    font-weight: 600;
  }
  .muted {
    margin-left: 4px;
  }
  .spark {
    width: 100%;
    height: 56px;
    margin-top: 12px;
    overflow: visible;
  }
  .line {
    fill: none;
    stroke: var(--warm);
    stroke-width: 1.8;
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
  dl {
    margin: 12px 0 0;
    padding-top: 12px;
    display: grid;
    grid-template-columns: repeat(2, 1fr);
    gap: 8px 12px;
    border-top: 1px solid var(--line);
  }
  .wide {
    grid-column: 1 / -1;
  }
  dt {
    font-size: 11.5px;
    color: var(--muted);
  }
  dd {
    margin: 1px 0 0;
    font-size: 14px;
    font-weight: 550;
  }
  .trouble {
    margin: 12px 0 0;
    padding: 7px 10px;
    font-size: 12.5px;
    color: var(--wait);
    background: color-mix(in srgb, var(--wait) 10%, transparent);
    border-radius: 8px;
  }
</style>
