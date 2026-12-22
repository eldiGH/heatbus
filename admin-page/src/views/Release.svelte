<!-- The house's release (§12.7), at the head of the devices: one quiet line while every device runs it, with the way
     to install another; a card while one is under way or went wrong: what the house does about it in a sentence, and
     its controls (hold it, let it run, try again after a failure). A release chosen from this computer opens the
     card too (`Upload.svelte`). How far each device is, its row below says. -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import { Act, type Command, type Outcome, type Seen, after } from '../lib/control.ts';
  import { type Overview, type Phase, atRest, phaseWords, rootFailure } from '../lib/updates.ts';
  import type { Upload } from '../lib/upload.ts';
  import UploadPart from './Upload.svelte';
  import { fold } from './moves.ts';

  let {
    overview: o,
    live,
    ask,
    upload,
  }: {
    /** Where the rollout stands. */
    overview: Overview;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command (`Link.ask`). */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's one upload of a release. */
    upload: Upload;
  } = $props();

  /** What failed on the root, where the rollout's own sentence is of something else. */
  let failure = $derived(rootFailure(o));
  let quiet = $derived(atRest(o));
  let root = $derived(o.rows.find((row) => row.device.path === 'root')?.device);
  const UNDER_WAY: readonly Phase[] = ['receiving', 'ready', 'trial', 'rolling'];
  /** Whether a release may be chosen now: not while the root takes or tries one, or the devices do. */
  let open = $derived(!UNDER_WAY.includes(o.phase));
  /** Whether nothing is chosen yet, so that the card has no part for it. */
  let unchosen = $derived($upload.kind === 'idle' || $upload.kind === 'reading');
  let sending = $derived($upload.kind === 'sending' || $upload.kind === 'stopping');
  /** Not while this page sends the release: "Stop" is what holds it then. */
  let pausable = $derived(!o.paused && o.phase !== 'halted' && o.phase !== 'refused' && !sending);
  let input = $state<HTMLInputElement>();
  /** What was pressed, until the feed shows it done. */
  const act = new Act<Command['type']>(after);
  $effect(() => {
    if (o.rows.length > 0) act.told();
  });
  onDestroy(() => {
    act.drop();
  });
  let asking = $derived($act.busy !== null);

  const TONE: Record<Phase, string> = {
    refused: 'bad',
    halted: 'bad',
    paused: 'wait',
    receiving: 'busy',
    ready: 'busy',
    trial: 'busy',
    rolling: 'busy',
    waiting: 'wait',
    behind: 'wait',
    done: 'ok',
  };

  function picked(): void {
    const file = input?.files?.[0];
    // The same file may be chosen again: only a change is told.
    if (input) input.value = '';
    if (file) void upload.choose(file);
  }

  function pause(pause: boolean) {
    void act.do(
      'rollout_pause',
      () => ask({ type: 'rollout_pause', pause }),
      () => (o.paused === pause ? 'yes' : 'no'),
    );
  }
  /** Whether something waits for "Try again". */
  let stuck = $derived(o.phase === 'halted' || o.rows.some((row) => row.standing.kind === 'cut_off'));
  let choosable = $derived(open && unchosen);
  let buttons = $derived(!quiet && (stuck || o.paused || pausable || failure !== null || choosable));
  /** Try again: what failed before may fail again before the page saw it going. */
  function retry() {
    const look = (): Seen => (stuck ? 'maybe' : 'yes');
    void act.do('rollout_retry', () => ask({ type: 'rollout_retry' }), look);
  }
  function dismiss() {
    void act.do(
      'release_seen',
      () => ask({ type: 'release_seen' }),
      () => (failure === null ? 'yes' : 'no'),
    );
  }
</script>

{#snippet spinner(of: Command['type'])}
  {#if $act.busy === of}<span class="spinner" aria-hidden="true"></span>{/if}
{/snippet}

{#snippet choose(words: string)}
  <button type="button" disabled={!live || $upload.kind === 'reading'} onclick={() => input?.click()}>
    {#if $upload.kind === 'reading'}<span class="spinner" aria-hidden="true"></span> Reading…{:else}{words}{/if}
  </button>
{/snippet}

<section class={{ card: true, release: true, rest: quiet && unchosen }} aria-label="Release" transition:fold>
  <input bind:this={input} type="file" accept=".release" aria-label="Release file" hidden onchange={picked} />
  {#if !quiet}
    <div class="part" transition:fold>
      <div class="card-top">
        <span class="label">{o.release === null ? 'Release' : `Release ${o.release}`}</span>
        {#if o.current < o.rows.length}
          <span class="count figures">{o.current} of {o.rows.length} run it</span>
        {/if}
      </div>
      {#if failure !== null && o.phase !== 'refused'}
        <p class="phase bad" transition:fold>{failure}</p>
      {/if}
    </div>
  {/if}
  <div class="say">
    <p class={['phase', TONE[o.phase], { quiet }]}>{phaseWords(o, live)}</p>
    {#if quiet && unchosen}{@render choose('Install a release')}{/if}
  </div>
  {#if buttons}
    <div class="buttons" transition:fold>
      {#if stuck}
        <button type="button" disabled={!live || asking} onclick={retry}>
          {@render spinner('rollout_retry')}
          Try again
        </button>
      {/if}
      {#if o.paused}
        <button
          type="button"
          disabled={!live || asking}
          onclick={() => {
            pause(false);
          }}
        >
          {@render spinner('rollout_pause')}
          Resume
        </button>
      {:else if pausable}
        <button
          type="button"
          disabled={!live || asking}
          onclick={() => {
            pause(true);
          }}
        >
          {@render spinner('rollout_pause')}
          Pause
        </button>
      {/if}
      {#if failure !== null}
        <button type="button" disabled={!live || asking} onclick={dismiss}>
          {@render spinner('release_seen')}
          Dismiss
        </button>
      {/if}
      {#if choosable}{@render choose('Install another release')}{/if}
    </div>
  {/if}
  {#if $act.error !== null}
    <p class="failed" role="alert" transition:fold>{$act.error}</p>
  {/if}
  {#if !unchosen}
    <UploadPart {upload} {live} running={root?.firmware ?? null} choose={open ? choose : null} />
  {/if}
</section>

<style>
  .release {
    transition:
      padding var(--move) var(--ease),
      background-color var(--move) var(--ease),
      border-color var(--move) var(--ease),
      box-shadow var(--move) var(--ease);
  }
  /* A line of the page's own, as long as there is nothing to do. */
  .rest {
    padding: 0;
    background: transparent;
    border-color: transparent;
    box-shadow: none;
  }
  .say {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 8px 16px;
  }
  .count {
    font-size: 13.5px;
    color: var(--muted);
  }
  .phase {
    margin: 10px 0 0;
    max-width: 640px;
    font-size: 17px;
    font-weight: 550;
    line-height: 1.4;
  }
  .phase.quiet {
    margin: 0;
    font-size: inherit;
    font-weight: inherit;
    color: var(--muted);
  }
  .phase.bad {
    color: var(--bad);
  }
  .phase.wait {
    color: var(--wait);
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
  button:hover:not(:disabled) {
    border-color: var(--faint);
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .failed {
    margin: 12px 0 0;
    color: var(--bad);
  }
</style>
