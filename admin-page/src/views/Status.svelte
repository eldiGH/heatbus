<!-- The link's state, as a pill in the header: live, connecting, restarting, or lost and when the next
     try is. -->
<script lang="ts">
  import type { Status } from '../lib/link.ts';
  import { span } from '../lib/time.ts';

  let {
    status,
    firmware,
    restarting,
    now,
    onretry,
  }: {
    status: Status;
    /** The root's firmware, as the feed last said. */
    firmware: string | null;
    /** Whether the root, lost, restarts (`restarts`). */
    restarting: boolean;
    now: number;
    onretry: () => void;
  } = $props();

  let label = $derived.by(() => {
    switch (status.kind) {
      case 'live':
        return 'Live';
      case 'checking':
      case 'connecting':
      case 'login':
        return 'Connecting';
      case 'lost':
        if (restarting) return 'Restarting';
        return `Lost for ${span(now - status.since)}`;
      case 'unavailable':
        return 'Waiting';
    }
  });
  let retryIn = $derived(
    (status.kind === 'lost' && !restarting) || status.kind === 'unavailable' ? Math.max(0, status.retryAt - now) : null,
  );
</script>

<div class="pill {status.kind}" role="status" aria-live="polite">
  <span class={restarting ? 'spinner' : 'dot'} aria-hidden="true"></span>
  <span class="figures">{label}</span>
  <!-- Only while it is sure: a root that restarts may come back with another. -->
  {#if status.kind === 'live' && firmware !== null}
    <span class="figures version" title="The root's firmware">{firmware}</span>
  {/if}
  {#if retryIn !== null}
    <button type="button" onclick={onretry} title="Try now">
      {retryIn < 1000 ? 'trying' : `retry in ${Math.ceil(retryIn / 1000)} s`}
    </button>
  {/if}
</div>

<style>
  .pill {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    height: 30px;
    padding: 0 12px;
    font-size: 13px;
    font-weight: 550;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 999px;
    transition: color var(--move) var(--ease);
    white-space: nowrap;
  }
  .version {
    font-weight: 450;
    color: var(--muted);
  }
  .dot {
    position: relative;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--faint);
    transition: background var(--slow) var(--ease);
  }
  .live .dot {
    background: var(--ok);
  }
  .live .dot::after {
    content: '';
    position: absolute;
    inset: 0;
    border-radius: 50%;
    background: var(--ok);
    animation: pulse 2s var(--ease) infinite;
  }
  .connecting .dot,
  .checking .dot,
  .unavailable .dot {
    background: var(--wait);
    animation: blink 1.2s ease-in-out infinite;
  }
  .lost .dot {
    background: var(--bad);
  }
  button {
    padding: 0;
    font-size: 12px;
    color: var(--muted);
    background: none;
    border: 0;
    cursor: pointer;
    text-decoration: underline dotted;
    text-underline-offset: 3px;
  }
  @keyframes pulse {
    from {
      opacity: 0.6;
      transform: scale(1);
    }
    to {
      opacity: 0;
      transform: scale(3);
    }
  }
  @keyframes blink {
    50% {
      opacity: 0.35;
    }
  }
</style>
