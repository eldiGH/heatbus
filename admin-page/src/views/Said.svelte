<!-- What became of the last thing set (`lib/said.ts`): on its way, there, or waiting for a device and why. -->
<script lang="ts">
  import type { Sign } from '../lib/said.ts';
  import { appear } from './moves.ts';

  let {
    sign,
    way = 'Saved, on its way…',
    there = 'Saved',
    plain = false,
  }: {
    sign: Sign;
    /** What is said while it is on its way, and once it is there. */
    way?: string;
    there?: string;
    /** Without its own background, beside what it speaks of. */
    plain?: boolean;
  } = $props();
</script>

<span class="place" role="status">
  {#if sign}
    <span class={['sign', sign.kind, { plain }]} in:appear>
      {#if sign.kind === 'way'}
        <span class="spinner" aria-hidden="true"></span> {way}
      {:else if sign.kind === 'there'}
        <span aria-hidden="true">✓</span> {there}
      {:else}
        {sign.why}
      {/if}
    </span>
  {/if}
</span>

<style>
  .sign {
    display: inline-block;
    padding: 3px 12px;
    font-size: 13px;
    font-weight: 600;
    border-radius: 999px;
  }
  .way {
    color: var(--muted);
    background: var(--surface-2);
  }
  .there {
    color: var(--ok);
    background: color-mix(in srgb, var(--ok) 12%, transparent);
  }
  .waits {
    color: var(--wait);
    background: color-mix(in srgb, var(--wait) 12%, transparent);
    border-radius: var(--radius-small);
  }
  .plain {
    padding: 0;
    background: none;
  }
  .spinner {
    width: 11px;
    height: 11px;
    vertical-align: -1px;
  }
</style>
