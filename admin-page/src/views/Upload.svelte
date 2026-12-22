<!-- A release chosen from this computer and sent to the root (`lib/upload.ts`), as a part of the release's card
     (`Release.svelte`): what installing it means, and once it is sent only a way to stop it, as the card says how far
     the root is. -->
<script lang="ts">
  import type { Snippet } from 'svelte';

  import { type Upload, installWords } from '../lib/upload.ts';
  import { fold } from './moves.ts';

  let {
    upload,
    running,
    live,
    choose,
  }: {
    upload: Upload;
    /** The root's firmware. */
    running: string | null;
    /** Whether the feed is open. */
    live: boolean;
    /** The button that chooses a file, saying `words`; `null` while none may be. */
    choose: Snippet<[words: string]> | null;
  } = $props();
</script>

<div class="upload" transition:fold>
  {#if $upload.kind === 'failed'}
    <p class="failed" role="alert" transition:fold>{$upload.reason}</p>
  {:else if $upload.kind === 'sending' || $upload.kind === 'stopping'}
    <p transition:fold>Sending {$upload.release.version}. Keep this page open until the root has it.</p>
  {:else if $upload.kind === 'chosen' || $upload.kind === 'checking'}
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
    {:else if $upload.kind === 'failed'}
      {#if $upload.release !== null}
        <button type="button" disabled={!live} onclick={() => upload.install()}>
          Try {$upload.release.version} again
        </button>
      {/if}
      {@render choose?.('Choose another file')}
      <button
        type="button"
        onclick={() => {
          upload.cancel();
        }}
      >
        Close
      </button>
    {/if}
  </div>
</div>

<style>
  .upload {
    margin-top: 18px;
    padding-top: 8px;
    border-top: 1px solid var(--line);
  }
  p {
    max-width: 640px;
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
