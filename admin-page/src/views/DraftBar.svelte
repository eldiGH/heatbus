<!-- Under what is edited as a draft (a room's week, the rooms' groups): that it is not saved yet, why the last save
     failed, and the buttons that save it or drop it. -->
<script lang="ts">
  import { fold } from './moves.ts';

  let {
    what,
    overtaken,
    error,
    saving,
    locked,
    save = 'Save',
    ondiscard,
    onsave,
  }: {
    /** What is edited, as in "The week was changed elsewhere". */
    what: string;
    /** It was changed elsewhere since the draft was begun. */
    overtaken: boolean;
    error: string | null;
    saving: boolean;
    /** It cannot be saved now. */
    locked: boolean;
    /** What the button that saves says, where saving does more than is seen above it. */
    save?: string;
    ondiscard: () => void;
    onsave: () => void;
  } = $props();
</script>

<div class="bar" transition:fold>
  <div class="said">
    <strong>Not saved yet.</strong>
    {#if overtaken}
      <span class="warn" transition:fold>{what} changed elsewhere meanwhile: saving replaces that.</span>
    {/if}
    {#if error}
      <span class="failed" role="alert" transition:fold>{error}</span>
    {/if}
  </div>
  <button type="button" class="button" disabled={saving} onclick={ondiscard}>Discard</button>
  <button type="button" class="button primary" disabled={locked} onclick={onsave}>
    {#if saving}<span class="spinner" aria-hidden="true"></span> Saving…{:else}{save}{/if}
  </button>
</div>

<style>
  .bar {
    margin-top: 16px;
    padding-top: 14px;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    border-top: 1px solid var(--line);
  }
  .said {
    margin-right: auto;
    display: flex;
    flex-direction: column;
    font-size: 13.5px;
  }
  .warn {
    color: var(--wait);
  }
  .failed {
    color: var(--bad);
  }
</style>
