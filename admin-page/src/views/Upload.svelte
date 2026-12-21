<!-- A release chosen from this computer and sent to the root (`lib/upload.ts`): the file, what installing it means,
     and once it is sent only a way to stop it, as the release's card above it says how far it is. -->
<script lang="ts">
  import { type Upload, installWords } from '../lib/upload.ts';
  import { fold } from './moves.ts';

  let {
    upload,
    running,
    live,
  }: {
    upload: Upload;
    /** The root's firmware. */
    running: string | null;
    /** Whether the feed is open. */
    live: boolean;
  } = $props();

  let input = $state<HTMLInputElement>();

  function picked(): void {
    const file = input?.files?.[0];
    // The same file may be chosen again: only a change is told.
    if (input) input.value = '';
    if (file) void upload.choose(file);
  }
</script>

<section class="card upload" transition:fold>
  <span class="label">Install a release</span>
  <input bind:this={input} type="file" accept=".release" aria-label="Release file" hidden onchange={picked} />

  {#if $upload.kind === 'idle' || $upload.kind === 'reading'}
    <p transition:fold>
      A signed release file, named like <code>heatbus-0.128.release</code>. The root takes it, then every device.
    </p>
  {:else if $upload.kind === 'failed'}
    <p class="failed" role="alert" transition:fold>{$upload.reason}</p>
  {:else if $upload.kind === 'sending' || $upload.kind === 'stopping'}
    <p transition:fold>Sending {$upload.release.version}. Keep this page open until the root has it.</p>
  {:else}
    <div class="part" transition:fold>
      <p class="chosen">Release {$upload.release.version}</p>
      <p>{installWords($upload.release.version, running)} The heating goes on meanwhile.</p>
    </div>
  {/if}

  <div class="buttons" in:fold>
    {#if $upload.kind === 'sending' || $upload.kind === 'stopping'}
      <button type="button" disabled={$upload.kind === 'stopping'} onclick={() => void upload.stop()}>
        {#if $upload.kind === 'stopping'}<span class="spinner" aria-hidden="true"></span> Stopping…{:else}Stop{/if}
      </button>
    {:else if $upload.kind === 'chosen' || $upload.kind === 'checking'}
      <button
        type="button"
        class="primary"
        disabled={!live || $upload.kind === 'checking'}
        onclick={() => upload.install()}
      >
        {#if $upload.kind === 'checking'}<span class="spinner" aria-hidden="true"></span> Checking…{:else}Install {$upload
            .release.version}{/if}
      </button>
      <button
        type="button"
        onclick={() => {
          upload.cancel();
        }}
      >
        Cancel
      </button>
    {:else}
      {#if $upload.kind === 'failed' && $upload.release !== null}
        <button type="button" disabled={!live} onclick={() => upload.install()}>
          Try {$upload.release.version} again
        </button>
      {/if}
      <button type="button" disabled={!live || $upload.kind === 'reading'} onclick={() => input?.click()}>
        {#if $upload.kind === 'reading'}<span class="spinner" aria-hidden="true"></span> Reading…{:else}Choose a file{/if}
      </button>
    {/if}
  </div>
</section>

<style>
  .upload {
    margin-top: 16px;
    max-width: 640px;
  }
  p {
    margin: 10px 0 0;
    color: var(--muted);
  }
  .chosen {
    font-size: 17px;
    font-weight: 550;
    color: inherit;
  }
  .failed {
    color: var(--bad);
  }
  .buttons {
    margin-top: 16px;
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
  }
  button {
    padding: 8px 16px;
    font-size: 14px;
    font-weight: 550;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 999px;
    cursor: pointer;
  }
  .primary {
    color: #fff;
    background: linear-gradient(135deg, var(--warm-2), var(--warm));
    border-color: transparent;
  }
  button:hover:not(:disabled) {
    border-color: var(--faint);
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
