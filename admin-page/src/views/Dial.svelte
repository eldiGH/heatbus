<!-- A duty cycle as a dial (`lib/cycle.ts`): its open part lit from the top round, what of it has passed brighter, and
     a mark that moves with the time. What it shows is said in words beside it. -->
<script lang="ts">
  import type { Dial } from '../lib/cycle.ts';

  let { open, at, heating, small = false }: Dial & { heating: boolean; small?: boolean } = $props();

  const SIZE = 100;
  let stroke = $derived(small ? 13 : 6);
  let radius = $derived((SIZE - stroke) / 2 - (small ? 4 : 3));
  let angle = $derived((at ?? 0) * 2 * Math.PI);
  /** What of the closed part has passed, from the open part's end. */
  let shut = $derived(at === null ? 0 : Math.max(0, at - open));
</script>

<svg class={{ dial: true, small, heating }} viewBox="0 0 {SIZE} {SIZE}" aria-hidden="true">
  <g fill="none" stroke-width={stroke} transform="rotate(-90 {SIZE / 2} {SIZE / 2})">
    {#snippet arc(name: string, from: number, length: number)}
      <circle
        class={name}
        cx={SIZE / 2}
        cy={SIZE / 2}
        r={radius}
        pathLength="1"
        stroke-dasharray="{length} 2"
        stroke-dashoffset={-from}
        visibility={length > 0 ? 'visible' : 'hidden'}
      />
    {/snippet}
    {@render arc('track', 0, 1)}
    {@render arc('open', 0, open)}
    {@render arc('passed', 0, at === null ? (heating ? open : 0) : Math.min(at, open))}
    {@render arc('shut', open, shut)}
  </g>
  {#if at !== null}
    <g transform="translate({SIZE / 2 + radius * Math.sin(angle)} {SIZE / 2 - radius * Math.cos(angle)})">
      <circle class="halo" r={stroke * 0.8} />
      <circle class="mark" r={stroke * 0.8} />
    </g>
  {/if}
</svg>

<style>
  .dial {
    display: block;
    width: 100%;
    height: 100%;
    overflow: visible;
  }
  g > circle {
    transition:
      stroke-dasharray var(--slow) var(--ease),
      stroke-dashoffset var(--slow) var(--ease);
  }
  .track {
    stroke: var(--line);
  }
  .open {
    stroke: color-mix(in srgb, var(--warm) 32%, transparent);
  }
  .passed {
    stroke: color-mix(in srgb, var(--warm) 55%, transparent);
  }
  .heating .passed {
    stroke: var(--warm);
  }
  .shut {
    stroke: var(--faint);
  }
  .mark {
    fill: var(--muted);
    stroke: var(--surface);
    stroke-width: 2;
  }
  .heating .mark {
    fill: var(--warm);
  }
  .halo {
    fill: var(--muted);
    opacity: 0;
  }
  .heating .halo {
    fill: var(--warm);
    animation: halo 2.4s var(--ease) infinite;
  }
  @keyframes halo {
    0% {
      transform: scale(1);
      opacity: 0.5;
    }
    70%,
    100% {
      transform: scale(2.4);
      opacity: 0;
    }
  }
</style>
