<!-- heatbus's mark: its initials, h and b, as one length of pipe, drawn as it appears: the stroke goes back over
     itself where a letter's stem is left, as a pen would. `src/icon.svg` is the same path. -->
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
  <path d="M8 7v18v-7.5a4 4 0 0 1 8 0V25V7v10.5a4 4 0 0 1 8 0v3.5a4 4 0 0 1-8 0" pathLength="1" />
</svg>

<style>
  svg {
    display: block;
    flex: none;
    filter: drop-shadow(0 6px 14px rgb(229 86 43 / 30%));
  }
  path {
    fill: none;
    stroke: #fff;
    stroke-width: 3;
    stroke-linecap: round;
    stroke-linejoin: round;
    stroke-dasharray: 1;
    stroke-dashoffset: 0;
  }
  .draw path {
    animation: lay 1.4s var(--ease) 0.15s both;
  }
  @keyframes lay {
    from {
      stroke-dashoffset: 1;
    }
  }
</style>
