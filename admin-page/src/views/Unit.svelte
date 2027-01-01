<!-- A room unit as a device, on its own page: how it is, and what it tells of itself (`lib/unit.ts`): its firmware and
     update, errors, sensors, supply, its past (`Past.svelte`), the coordinator it hangs on, and its restart. -->
<script lang="ts">
  import { health } from '../lib/attention.ts';
  import type { Command, Outcome } from '../lib/control.ts';
  import { NONE, errorWords, whole } from '../lib/format.ts';
  import type { Device } from '../lib/messages.ts';
  import { href, itemOf } from '../lib/route.ts';
  import type { House } from '../lib/tree.ts';
  import { countWords, sensorsWords, unitWords, volts, whereOf } from '../lib/unit.ts';
  import { isFailure, release, standing, standingWords, updateOf } from '../lib/updates.ts';

  import Past from './Past.svelte';
  import Progress from './Progress.svelte';
  import Restart from './Restart.svelte';
  import { fold } from './moves.ts';

  let {
    unit,
    house,
    now,
    rootTime,
    live,
    ask,
  }: {
    unit: Device;
    house: House;
    now: number;
    /** The root's clock now; `null` while it is not known. */
    rootTime: number | null;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const clock = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' });

  let update = $derived(standing(house, unit));
  let pending = $derived(update.kind !== 'current' && update.kind !== 'unknown');
  let updateWords = $derived(pending ? standingWords(update, release(house)) : null);
  let going = $derived(updateOf(house, unit.path, update, now));
  let bar = $derived(going.bar);
  let silent = $derived(unit.stale && unit.since !== null ? `Silent since ${clock.format(unit.since)}` : null);
  let where = $derived(whereOf(house, unit.path));
  let count = $derived(countWords(unit.errorCount));
</script>

<!-- Its card grows out of its line on Devices or on its coordinator's page (`views/travel.ts`), as a coordinator's does. -->
<section class="card" data-shared="{itemOf({ view: 'device', path: unit.path })}/card">
  <div class="label">State</div>
  <div class="how">
    <span class="dot {health(unit)}" aria-hidden="true"></span>
    <span class="name">{unitWords(unit, silent)}</span>
  </div>
  <dl class="facts">
    <div>
      <dt>Firmware</dt>
      <dd class="figures">{unit.firmware ?? NONE}</dd>
    </div>
    <div>
      <dt>Sensors</dt>
      <dd class={{ errors: unit.unit?.sensorsOk === false }}>{sensorsWords(unit.unit)}</dd>
    </div>
    <div>
      <dt>Supply</dt>
      <dd class="figures">{volts(unit.unit?.supply ?? null)}</dd>
    </div>
    <div>
      <dt>Its chip</dt>
      <dd class="figures">{whole(unit.unit?.chip ?? null, '°C')}</dd>
    </div>
    {#if updateWords}
      <div class="wide" transition:fold>
        <dt>Update</dt>
        <dd class={{ figures: true, errors: isFailure(update) }}>
          {updateWords}
          {#if going.pace}<span class="age">{going.pace}</span>{/if}
          {#if bar !== null}
            <span class="part" transition:fold><Progress value={bar} /></span>
          {/if}
        </dd>
      </div>
    {/if}
    <div class="wide">
      <dt>Errors</dt>
      <dd class={{ errors: unit.errors.length > 0 }}>
        {unit.errors.length > 0 ? errorWords(unit.errors) : 'None now'}
      </dd>
      {#if count}<dd class="age">{count}</dd>{/if}
    </div>
    <Past device={unit} {rootTime} />
  </dl>
  {#if where}
    <a class="row-link where" href={href(where.to)}>
      <span class="what">
        <span class="name">{where.words}</span>
        <span class="sub">The line it is reached by</span>
      </span>
      <span class="chevron" aria-hidden="true">›</span>
    </a>
  {/if}
  <Restart device={unit} {live} {ask} />
</section>

<style>
  .how {
    margin-top: 12px;
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .wide {
    grid-column: 1 / -1;
  }

  .errors {
    color: var(--wait);
  }

  .where {
    margin-top: 10px;
  }
</style>
