<!-- A release's rollout as it goes (§12.7): what the house does about the release, as one line and its controls
     (hold it, let it run, try again after a failure), then the devices that do not run it yet, each with where
     its update stands. A device's version and state are also on its row under Devices and on its page; here is
     only what is still to happen. Below the release, another one is chosen and sent (`Upload.svelte`). -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import { Act, type Command, type Outcome, type Seen, after } from '../lib/control.ts';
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
  import Rows from './Rows.svelte';
  import UploadCard from './Upload.svelte';
  import { appear, fold } from './moves.ts';

  let {
    house,
    now,
    live,
    restarting,
    ask,
    upload,
  }: {
    house: House;
    /** The page's clock, each second: a trial's bar goes by it. */
    now: number;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Whether the root said that it restarts. */
    restarting: boolean;
    /** Ask the root for a command (`Link.ask`). */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's one upload of a release. */
    upload: Upload;
  } = $props();

  let o = $derived(overview(live ? house : whileLost(house, restarting)));
  type Row = (typeof o.rows)[number];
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

  /** How far `standing`, the device's at `path`, is. */
  function bar(standing: Standing, path: string): number | null {
    return progress(standing, house.trials.get(path), now);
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

<div class="page-heading">
  <h1 class="page-title">Updates</h1>
  {#if o.release !== null && o.rows.length > 0}
    <span class="summary figures" in:appear>{o.current} of {o.rows.length} run {o.release}</span>
  {/if}
</div>

<section class="card release">
  <span class="label">{o.release === null ? 'Release' : `Release ${o.release}`}</span>
  {#if failure !== null && o.phase !== 'refused'}
    <p class="phase bad" transition:fold>{failure}</p>
  {/if}
  <p class="phase {TONE[o.phase]}">{phaseWords(o, live)}</p>
  {#if root && (root.kind === 'receiving' || root.kind === 'trying') && bar(root, 'root') !== null}
    <div class="part" transition:fold>
      <Progress value={bar(root, 'root') ?? 0} />
    </div>
  {/if}
  {#if o.phase !== 'done' || o.paused}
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
      {:else if o.phase !== 'halted' && o.phase !== 'refused'}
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
    </div>
  {/if}
  {#if $act.error !== null}
    <p class="failed" role="alert" transition:fold>{$act.error}</p>
  {/if}
</section>

{#if open || $upload.kind !== 'idle'}
  <UploadCard {upload} {live} running={house.devices.get('root')?.firmware ?? null} />
{/if}

{#if pending.length > 0}
  <section class="card list" transition:fold>
    <span class="label">Still to happen</span>
    <Rows items={pending} key={({ device }: Row) => device.path}>
      {#snippet row({ device, standing }: Row)}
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
              <span class="part" transition:fold><Progress value={bar(standing, device.path) ?? 0} /></span>
            {/if}
          </span>
          <span class="chevron" aria-hidden="true">›</span>
        </a>
      {/snippet}
    </Rows>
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
    display: block;
    margin-top: 2px;
    font-size: 13.5px;
  }
  .standing.bad {
    color: var(--bad);
  }
</style>
