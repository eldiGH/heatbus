<!-- The house's configuration kept as a file, and a file restored (`lib/restore.ts`): what a file would change is shown
     before anything is. -->
<script lang="ts">
  import { fade, slide } from 'svelte/transition';

  import type { Backups, Preview } from '../lib/restore.ts';

  let {
    backups,
    live,
  }: {
    backups: Backups;
    /** Whether the feed is open. */
    live: boolean;
  } = $props();

  const motion = { duration: 200 };

  let input = $state<HTMLInputElement>();
  let busy = $derived($backups.kind === 'reading' || $backups.kind === 'restoring');

  function picked(): void {
    const file = input?.files?.[0];
    // The same file may be chosen again: only a change is told.
    if (input) input.value = '';
    if (file) void backups.choose(file.name, file);
  }

  function put(): void {
    backups.cancel();
  }
</script>

{#snippet notes(lines: readonly string[])}
  {#each lines as line (line)}
    <p class="note">{line}</p>
  {/each}
{/snippet}

{#snippet chosen({ file, rooms, cleared, notes: known, changes }: Preview)}
  <div transition:slide={motion}>
    <p><strong>{file}</strong></p>
    {#if changes === 0}
      <p>The house is set as this file says already.</p>
    {:else}
      <p>
        {rooms.length === 0 ? 'It has no rooms.' : `Its rooms: ${rooms.join(', ')}.`}
        Everything set now becomes what the file says, and goes back to the default where it says nothing.
      </p>
      {#if cleared.length > 0}
        <p class="note">Not in the file, so cleared: {cleared.join(', ')}.</p>
      {/if}
    {/if}
    {@render notes(known)}
  </div>
{/snippet}

<section class="card">
  <div class="label">Backup</div>
  <p class="hint">
    Every room, its week, the groups and these settings as a file you can read, edit and restore. The passwords are not
    in it: a restore leaves them as they are.
  </p>
  <input
    bind:this={input}
    type="file"
    accept=".toml"
    aria-label="Backup file"
    hidden
    disabled={!live || busy}
    onchange={picked}
  />

  <div aria-live="polite">
    {#if $backups.kind === 'saved'}
      <div transition:slide={motion}>
        <!-- The browser does not tell a page whether it kept the file: it may ask first, or refuse a second one. -->
        <p><strong>{$backups.file}</strong> was given to your browser: look in its downloads.</p>
        {@render notes($backups.notes)}
      </div>
    {:else if $backups.kind === 'chosen'}
      {@render chosen($backups.preview)}
    {:else if $backups.kind === 'restoring'}
      <div transition:slide={motion}>
        <p>Restoring. Keep this page open.</p>
        <progress max={$backups.all} value={$backups.done} aria-label="Restored"></progress>
      </div>
    {:else if $backups.kind === 'restored'}
      <div transition:slide={motion}>
        <p class="done">Restored.</p>
        {@render notes($backups.notes)}
      </div>
    {:else if $backups.kind === 'failed'}
      <p class="failed" role="alert" in:fade={motion}>{$backups.reason}</p>
    {/if}
  </div>

  <div class="buttons">
    {#if $backups.kind === 'chosen'}
      {#if $backups.preview.changes > 0}
        <button type="button" class="button primary" disabled={!live} onclick={() => void backups.restore()}>
          Restore
        </button>
      {/if}
      <button type="button" class="button" onclick={put}>
        {$backups.preview.changes > 0 ? 'Cancel' : 'Close'}
      </button>
    {:else}
      <button type="button" class="button" disabled={!live || busy} onclick={() => void backups.save()}>
        {#if $backups.kind === 'reading' && $backups.why === 'save'}
          <span class="spinner" aria-hidden="true"></span> Reading the house…
        {:else}
          Download a backup
        {/if}
      </button>
      <button type="button" class="button" disabled={!live || busy} onclick={() => input?.click()}>
        {#if $backups.kind === 'reading' && $backups.why === 'check'}
          <span class="spinner" aria-hidden="true"></span> Checking the file…
        {:else}
          Restore from a file…
        {/if}
      </button>
    {/if}
  </div>
</section>

<style>
  .card {
    max-width: 640px;
  }
  p:not(.hint) {
    margin: 12px 0 0;
    overflow-wrap: anywhere;
  }
  .note {
    font-size: 14px;
    color: var(--wait);
  }
  .done {
    font-weight: 600;
    color: var(--ok);
  }
  .failed {
    color: var(--bad);
  }
  progress {
    margin-top: 10px;
    width: 100%;
    accent-color: var(--warm);
  }
  .buttons {
    margin-top: 16px;
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
  }
</style>
