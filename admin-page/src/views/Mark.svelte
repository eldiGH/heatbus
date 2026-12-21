<!-- heatbus's mark: three nodes on a bus that runs on past them, and heat rising from each. The heat is drawn as it
     appears, each wave from its node up. `src/icon.svg` is the same drawing. -->
<script lang="ts">
  let { size = 40, draw = false }: { size?: number; draw?: boolean } = $props();
</script>

<svg class={{ draw }} width={size} height={size} viewBox="0 0 32 32" aria-hidden="true">
  <defs>
    <linearGradient id="mark-fill" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="var(--warm-2)" />
      <stop offset="1" stop-color="var(--warm)" />
    </linearGradient>
  </defs>
  <rect width="32" height="32" rx="9" fill="url(#mark-fill)" />
  <path class="bus" d="M5 24.3H27" />
  {#each [9.5, 16, 22.5] as x (x)}
    <circle cx={x} cy="24.3" r="2.7" />
    <path class="heat" d="M{x} 18.8q-2.4-3.1 0-6.2t0-6.2" pathLength="1" />
  {/each}
</svg>

<style>
  svg {
    display: block;
    flex: none;
    filter: drop-shadow(0 6px 14px rgb(229 86 43 / 30%));
  }
  circle {
    fill: #fff;
  }
  path {
    fill: none;
    stroke: #fff;
    stroke-linecap: round;
  }
  .bus {
    stroke-width: 1.6;
  }
  .heat {
    stroke-width: 2.6;
    /* The gap is longer than the path, and the start a little past it: at 1 a round cap shows as a dot. */
    stroke-dasharray: 1 2;
    stroke-dashoffset: 0;
  }
  .draw .heat {
    animation: lay 1.4s var(--ease) 0.15s both;
  }
  @keyframes lay {
    from {
      stroke-dashoffset: 1.05;
    }
  }
</style>
