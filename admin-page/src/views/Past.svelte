<!-- What a device tells of its past (`lib/history.ts`), as facts in its State card: for how long it has run, its last
     error, and how many polls of it failed. -->
<script lang="ts">
  import { failedWords, lastErrorWords, runningWords } from '../lib/history.ts';
  import type { Device } from '../lib/messages.ts';

  let {
    device,
    rootTime,
  }: {
    device: Device;
    /** The root's clock now; `null` while it is not known. */
    rootTime: number | null;
  } = $props();

  const DAY_MS = 24 * 3_600_000;
  const time = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' });
  const day = new Intl.DateTimeFormat(undefined, {
    day: 'numeric',
    month: 'short',
    hour: '2-digit',
    minute: '2-digit',
  });
  /** A moment: the time, with its day where that is not within the last one. */
  function at(moment: number): string {
    return (rootTime !== null && rootTime - moment < DAY_MS ? time : day).format(moment);
  }

  let running = $derived(runningWords(device, rootTime));
  let error = $derived(lastErrorWords(device));
  let failed = $derived(failedWords(device.failedPolls));
</script>

{#if device.started !== null}
  <div>
    <dt>Last start</dt>
    <dd class="figures">{at(device.started)}</dd>
    {#if running}<dd class="age">{running}</dd>{/if}
  </div>
{/if}
{#if failed}
  <div>
    <dt>Failed polls</dt>
    <dd class="figures">{failed}</dd>
    <dd class="age">Since its coordinator started</dd>
  </div>
{/if}
{#if device.started !== null || error !== null}
  <div class="wide">
    <dt>Last error</dt>
    <dd>{error ?? 'None since its start'}</dd>
    {#if device.lastError}
      <dd class="age">{device.lastError.at === null ? 'More than 18 h ago' : `At ${at(device.lastError.at)}`}</dd>
    {/if}
  </div>
{/if}

<style>
  .wide {
    grid-column: 1 / -1;
  }
</style>
