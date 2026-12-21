<!-- How far something is, 0 to 100, as a bar that moves to each value. -->
<script lang="ts">
  let { value }: { value: number } = $props();
</script>

<div class="bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={value}>
  <div class="done" style:width="{Math.min(100, Math.max(0, value))}%"></div>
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
  .done {
    height: 100%;
    background: var(--warm);
    border-radius: 999px;
    transition: width 0.9s linear;
  }
  @media (prefers-reduced-motion: reduce) {
    .done {
      transition: none;
    }
  }
</style>
