<!-- What a device tells of its past (`lib/history.ts`), as facts in its State card: for how long it has run, its last
     error, how many polls of it failed, and its last crash, a panic's file named by the root. -->
<script lang="ts" module>
  /** The files' names the root gave, for every device's page. */
  const sources = new Sources(text);
</script>

<script lang="ts">
  import { text } from '../lib/api.ts';
  import { crashWhen, crashWords, failedWords, lastErrorWords, runningWords, Sources } from '../lib/history.ts';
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

  let crash = $derived(device.crash);
  /** The hash of the file a panic named, and the path the root gave for it. */
  let place = $derived(crash?.kind === 'panic' ? crash.place : null);
  const named = $state({ place: null as number | null, file: null as string | null });
  $effect(() => {
    const asked = place;
    if (asked === null) return;
    void sources.name(asked).then((file) => {
      [named.place, named.file] = [asked, file];
    });
  });
  let file = $derived(named.place === place ? named.file : null);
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
{#if crash}
  <div class="wide">
    <dt>Last crash</dt>
    <dd class="place">{crashWords(crash, file)}</dd>
    <dd class="age">{crashWhen(crash)}</dd>
  </div>
{/if}

<style>
  .wide {
    grid-column: 1 / -1;
  }

  /* A path has no spaces to break at. */
  .place {
    overflow-wrap: anywhere;
  }
</style>
