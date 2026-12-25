<!-- What controls a room, on its page: its room unit, or a duty cycle where it is meant to have none (`lib/place.ts`), a draft until saved (`lib/draft.ts`), what it takes
     from another room said first, and how that unit is, which leads to its own page; and where its loops are, which
     is set on that coordinator's page (`Manifold.svelte`); all of them are opened or closed by hand here
     (`TryLoops.svelte`). -->
<script lang="ts">
  import { health } from '../lib/attention.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import { type Command, type Outcome, SHARE_STEP } from '../lib/control.ts';
  import { onDuty, percent } from '../lib/format.ts';
  import type { Device, Zone } from '../lib/messages.ts';
  import { byHandWords } from '../lib/channels.ts';
  import { byHand, loopsOf, loopsState } from '../lib/manifold.ts';
  import { DUTY, unitChoices, unitError, unitLoss } from '../lib/place.ts';
  import { href } from '../lib/route.ts';
  import type { House } from '../lib/tree.ts';
  import { unitWords } from '../lib/unit.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import Stepper from './Stepper.svelte';
  import TryLoops from './TryLoops.svelte';
  import { fold } from './moves.ts';

  let {
    zone,
    unit,
    house,
    live,
    rootTime,
    ask,
    drafts,
  }: {
    zone: Zone;
    /** Its room unit, where the root holds one there. */
    unit: Device | undefined;
    house: House;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** The time by the root's clock; `null` while it is not known. */
    rootTime: number | null;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const draft = drafts.place(zone.zone);

  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
  let noUnit = $derived(form && unitError(house, zone, form.unit));
  let lost = $derived(form && $draft.changed ? unitLoss(house, zone, form) : null);
  /** How it is controlled now, under the choice's name. */
  let state = $derived(
    zone.unit !== null ? 'Not found on its port' : onDuty(zone) ? 'By the clock alone' : 'Nothing yet',
  );
  let loops = $derived(loopsOf(house, zone));
  let flow = $derived(loopsState(house, zone));
  let tested = $derived(byHand(house, zone));
</script>

{#if form}
  <section class="card">
    <div class="card-top">
      <div class="label">Control and loops</div>
      <Said sign={$draft.said} />
    </div>

    <!-- One row for what controls it: how its unit is, which leads to its page, and the choice of what it is. -->
    <div class="unit">
      {#if unit}
        <a class="row-link" href={href({ view: 'device', path: unit.path })}>
          <span class="dot {health(unit)}" aria-hidden="true"></span>
          <span class="what">
            <span class="name">Controlled by</span>
            <span class="sub">Its room unit: {unitWords(unit, null)}</span>
          </span>
        </a>
      {:else}
        <span class="what">
          <span class="name">Controlled by</span>
          <span class="sub">{state}</span>
        </span>
      {/if}
      <select
        class="input"
        aria-label="Controlled by"
        disabled={locked}
        value={form.unit}
        onchange={(event) => {
          draft.edit({ unit: event.currentTarget.value });
        }}
      >
        {#each unitChoices(house, zone, form.unit) as [path, words] (path)}<option value={path}>{words}</option>{/each}
      </select>
    </div>
    <!-- Once it runs, its share is set at the page's top. -->
    {#if form.unit === DUTY && !onDuty(zone)}
      <div class="setting" transition:fold>
        <span>
          Open for this share of the time
          <span class="hint">With no thermometer in the room, its loops open and close by the clock.</span>
        </span>
        <Stepper
          small
          label="Share of the time open"
          value={form.share}
          min={0}
          max={100}
          step={SHARE_STEP}
          words={percent}
          disabled={locked}
          onchange={(share: number) => {
            draft.edit({ share });
          }}
        />
      </div>
    {/if}
    {#if noUnit}
      <p class="wrong" transition:fold role="alert">{noUnit}</p>
    {/if}

    {#if lost}
      <p class="wrong" transition:fold>{lost}</p>
    {/if}
    {#if $draft.changed}
      <DraftBar
        what="What controls the room was"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        locked={locked || noUnit !== null}
        ondiscard={() => {
          draft.discard();
        }}
        onsave={() => draft.save()}
      />
    {/if}

    <div class="loops">
      <a class="row-link" href={href({ view: 'device', path: loops.board })}>
        <span class="what">
          <span class="name">{loops.name}</span>
          {#if flow}<span class={{ flow: true, open: flow.open }}>{flow.words}</span>{/if}
          {#if tested}<span class="sub figures">{byHandWords({ ...tested, room: false }, rootTime)}</span>{/if}
          <span class="sub">{loops.sub}</span>
        </span>
        <span class="chevron" aria-hidden="true">›</span>
      </a>
      {#if zone.channels !== 0}
        {#key zone.board}
          <TryLoops {zone} board={house.devices.get(zone.board)} {live} {ask} />
        {/key}
      {/if}
    </div>
  </section>
{/if}

<style>
  .card {
    max-width: 640px;
  }
  .unit {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .unit > .row-link,
  .unit > .what {
    flex: 1;
    min-width: 0;
  }
  .unit > .what {
    padding: 10px 0;
  }
  .unit > .input {
    flex: none;
    width: 45%;
    max-width: 220px;
  }
  .loops {
    margin-bottom: -10px;
    border-top: 1px solid var(--line);
  }
  .flow {
    font-size: 13px;
    color: var(--muted);
  }
  .flow.open {
    color: var(--warm);
  }
  .setting .hint {
    display: block;
  }
  .wrong {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--wait);
  }
</style>
