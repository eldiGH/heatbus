<!-- A release's rollout as it goes (§12.7): what the house does about the release, as one line and its controls
     (hold it, let it run, try again after a failure), then the devices that do not run it yet, each with where
     its update stands. A device's version and state are also on its row under Devices and on its page; here is
     only what is still to happen. Below the release, another one is chosen and sent (`Upload.svelte`). -->
<script lang="ts">
  import { flip } from 'svelte/animate';
  import { fade, slide } from 'svelte/transition';

  import { type Command, type Outcome, outcomeWords } from '../lib/control.ts';
  import { deviceName, pathWords } from '../lib/format.ts';
  import { href } from '../lib/route.ts';
  import { type House, zoneOf } from '../lib/tree.ts';
  import {
    type Phase,
    type Standing,
    isFailure,
    overview,
    phaseWords,
    progress,
    rootFailure,
    standingWords,
    whileLost,
  } from '../lib/updates.ts';
  import type { Upload } from '../lib/upload.ts';
  import Progress from './Progress.svelte';
  import UploadCard from './Upload.svelte';

  let {
    house,
    now,
    live,
    ask,
    upload,
  }: {
    house: House;
    /** The page's clock, each second: a trial's bar goes by it. */
    now: number;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command (`Link.ask`). */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's one upload of a release. */
    upload: Upload;
  } = $props();

  let o = $derived(overview(live ? house : whileLost(house)));
  /** The devices with something still to happen; what the root did not take is said above them. */
  let pending = $derived(
    o.rows.filter(({ standing: { kind } }) => kind !== 'current' && kind !== 'refused' && kind !== 'back'),
  );
  /** What failed on the root, where the rollout's own sentence is of something else. */
  let failure = $derived(rootFailure(o));
  let root = $derived(o.rows.find((row) => row.device.path === 'root')?.standing);
  const UNDER_WAY: readonly Phase[] = ['receiving', 'ready', 'trial', 'rolling'];
  /** Whether a release may be chosen now: not while the root takes or tries one, or the devices do. */
  let open = $derived(o.rows.length > 0 && !UNDER_WAY.includes(o.phase));
  let asking = $state(false);
  let error = $state<string | null>(null);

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

  /** How far `standing`, the device's at `path`, is. */
  function bar(standing: Standing, path: string): number | null {
    return progress(standing, house.trials.get(path), now);
  }

  async function send(command: Command): Promise<void> {
    asking = true;
    error = null;
    const outcome = await ask(command);
    asking = false;
    if (outcome.kind !== 'done') error = outcomeWords(outcome);
  }
</script>

<div class="page-heading">
  <h1 class="page-title">Updates</h1>
  {#if o.release !== null && o.rows.length > 0}
    <span class="summary figures" in:fade>{o.current} of {o.rows.length} run {o.release}</span>
  {/if}
</div>

<section class="card release">
  <span class="label">{o.release === null ? 'Release' : `Release ${o.release}`}</span>
  {#if failure !== null && o.phase !== 'refused'}
    <p class="phase bad" transition:slide={{ duration: 200 }}>{failure}</p>
  {/if}
  <p class="phase {TONE[o.phase]}">{phaseWords(o, live)}</p>
  {#if root && (root.kind === 'receiving' || root.kind === 'trying') && bar(root, 'root') !== null}
    <div transition:slide={{ duration: 200 }}>
      <Progress value={bar(root, 'root') ?? 0} />
    </div>
  {/if}
  {#if o.phase !== 'done' || o.paused}
    <div class="buttons" transition:slide={{ duration: 200 }}>
      {#if o.phase === 'halted' || o.rows.some((row) => row.standing.kind === 'cut_off')}
        <button type="button" disabled={!live || asking} onclick={() => send({ type: 'rollout_retry' })}>
          Try again
        </button>
      {/if}
      {#if o.paused}
        <button type="button" disabled={!live || asking} onclick={() => send({ type: 'rollout_pause', pause: false })}>
          Resume
        </button>
      {:else if o.phase !== 'halted' && o.phase !== 'refused'}
        <button type="button" disabled={!live || asking} onclick={() => send({ type: 'rollout_pause', pause: true })}>
          Pause
        </button>
      {/if}
      {#if failure !== null}
        <button type="button" disabled={!live || asking} onclick={() => send({ type: 'release_seen' })}>
          Dismiss
        </button>
      {/if}
    </div>
  {/if}
  {#if error !== null}
    <p class="failed" role="alert" in:fade>{error}</p>
  {/if}
</section>

{#if open || $upload.kind !== 'idle'}
  <UploadCard {upload} {live} running={house.devices.get('root')?.firmware ?? null} />
{/if}

{#if pending.length > 0}
  <section class="card list" transition:fade={{ duration: 200 }}>
    <span class="label">Still to happen</span>
    <ul class="rows">
      {#each pending as { device, standing } (device.path)}
        <li animate:flip={{ duration: 300 }} in:fade={{ duration: 250 }} out:fade={{ duration: 200 }}>
          <a class="row-link" href={href({ view: 'device', path: device.path })}>
            <span class="what">
              <span class="name">{deviceName(device, zoneOf(house.zones, device.path))}</span>
              <span class="sub">
                {pathWords(device.path)}{device.firmware ? ` · ${device.firmware}` : ''}
              </span>
              <span class={{ standing: true, bad: isFailure(standing) }}>
                {standingWords(standing, o.release)}
              </span>
              {#if bar(standing, device.path) !== null}
                <Progress value={bar(standing, device.path) ?? 0} />
              {/if}
            </span>
            <span class="chevron" aria-hidden="true">›</span>
          </a>
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  .release {
    max-width: 640px;
  }
  .phase {
    margin: 10px 0 0;
    font-size: 17px;
    font-weight: 550;
    line-height: 1.4;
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
  .list {
    margin-top: 16px;
    padding: 16px 20px 8px;
  }
  .standing {
    margin-top: 2px;
    font-size: 13.5px;
  }
  .standing.bad {
    color: var(--bad);
  }
</style>
