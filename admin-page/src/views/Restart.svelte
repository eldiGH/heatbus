<!-- A device's restart from its page (`lib/history.ts`): asked for, confirmed, sent once, and over when the device
     tells a new start. -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import type { Command, Outcome } from '../lib/control.ts';
  import { Restart } from '../lib/history.ts';
  import type { Device } from '../lib/messages.ts';
  import { fold } from './moves.ts';

  let {
    device,
    live,
    ask,
  }: {
    device: Device;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  // svelte-ignore state_referenced_locally
  const restart = new Restart(device.path, {
    ask: (command) => ask(command),
    after: (ms, f) => {
      const timer = setTimeout(f, ms);
      return () => {
        clearTimeout(timer);
      };
    },
  });
  $effect(() => {
    restart.feed(device.started);
  });
  onDestroy(() => {
    restart.drop();
  });

  /** What a restart does besides starting the device anew. */
  let warning = $derived(
    device.path === 'root'
      ? 'This page loses the root for some seconds and comes back by itself. Nothing below it is read meanwhile.'
      : device.kind === 'coordinator'
        ? 'It stops regulating for some seconds, and everything below it stops answering until it is back.'
        : 'It stops answering for some seconds. Its room heats on by what it last told.',
  );
</script>

<div class="restart">
  {#if $restart.phase === 'confirming'}
    <div class="part" transition:fold>
      <p class="warning">{warning}</p>
      <div class="buttons">
        <button type="button" class="button danger" disabled={!live} onclick={() => restart.restart()}>
          Restart it
        </button>
        <button
          type="button"
          class="button"
          onclick={() => {
            restart.confirm(false);
          }}
        >
          Cancel
        </button>
      </div>
    </div>
  {:else}
    <div class="buttons" transition:fold>
      <button
        type="button"
        class="button"
        disabled={!live || device.stale || $restart.phase !== 'idle'}
        onclick={() => {
          restart.confirm(true);
        }}
      >
        {#if $restart.phase === 'asking' || $restart.phase === 'waiting'}
          <span class="spinner" aria-hidden="true"></span> Restarting…
        {:else}
          Restart…
        {/if}
      </button>
      {#if $restart.phase === 'done'}
        <span class="done" role="status" transition:fold><span aria-hidden="true">✓</span> Restarted</span>
      {:else if $restart.phase === 'unseen'}
        <span class="unseen" role="status" transition:fold>
          Asked to restart. Whether it did cannot be seen while the root's clock is not set.
        </span>
      {/if}
    </div>
  {/if}
  {#if $restart.error}
    <p class="failed" role="alert" transition:fold>{$restart.error}</p>
  {/if}
</div>

<style>
  .restart {
    margin-top: 16px;
    padding-top: 14px;
    border-top: 1px solid var(--line);
  }
  .buttons {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
  }
  .warning {
    margin: 0 0 10px;
    font-size: 13px;
    color: var(--muted);
  }
  .danger,
  .failed {
    color: var(--bad);
  }
  .failed {
    margin: 10px 0 0;
    font-size: 13px;
  }
  .unseen {
    font-size: 13px;
    color: var(--muted);
  }
  .done {
    font-size: 13px;
    font-weight: 600;
    color: var(--ok);
  }
</style>
