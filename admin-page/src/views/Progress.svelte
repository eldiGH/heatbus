<!-- How far something is, 0 to 100, as a bar that moves on evenly from each figure to the next (`Pace`). -->
<script lang="ts">
  import { Pace } from '../lib/motion.ts';

  let { value, label = 'Progress' }: { value: number; label?: string } = $props();

  let shown = $derived(Math.min(100, Math.max(0, value)));
  const pace = new Pace();
  /** How long the bar takes to `shown`: worked out once for each. */
  let ms = $derived(pace.next(shown, performance.now()));
</script>

<div class="bar" role="progressbar" aria-label={label} aria-valuemin="0" aria-valuemax="100" aria-valuenow={shown}>
  <div class="done" style:translate="{shown - 100}%" style:transition-duration="{ms}ms"></div>
</div>

<style>
  .bar {
    margin-top: 8px;
    height: 5px;
    max-width: 360px;
    background: var(--line);
    border-radius: 999px;
    overflow: hidden;
  }
  /* As wide as the bar and moved in from its left: its end stays round, and nothing is laid out as it moves. At one
     speed, not eased: an eased bar would slow down before every figure. */
  .done {
    height: 100%;
    background: var(--warm);
    border-radius: 999px;
    transition: translate linear;
  }
</style>
