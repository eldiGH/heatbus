<!-- Where a room is, on its page: its room unit (`lib/place.ts`), a draft until saved (`lib/draft.ts`), what it takes
     from another room said first; and where its loops are, which is set on that coordinator's page
     (`Manifold.svelte`). -->
<script lang="ts">
  import type { Drafts } from '../lib/drafts.ts';
  import type { Zone } from '../lib/messages.ts';
  import { loopsOf } from '../lib/manifold.ts';
  import { unitChoices, unitError, unitLoss } from '../lib/place.ts';
  import { href } from '../lib/route.ts';
  import type { House } from '../lib/tree.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import { fold } from './moves.ts';

  let {
    zone,
    house,
    live,
    drafts,
  }: {
    zone: Zone;
    house: House;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const draft = drafts.place(zone.zone);

  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
  let noUnit = $derived(form && unitError(house, zone, form.unit));
  let lost = $derived(form && $draft.changed ? unitLoss(house, zone, form) : null);
  let loops = $derived(loopsOf(zone));
</script>

{#if form}
  <section class="card">
    <div class="card-top">
      <div class="label">Room unit and loops</div>
      <Said sign={$draft.said} />
    </div>

    <label class="setting">
      <span>Room unit</span>
      <select
        class="input"
        disabled={locked}
        value={form.unit}
        onchange={(event) => {
          draft.edit({ unit: event.currentTarget.value });
        }}
      >
        {#each unitChoices(house, zone, form.unit) as [path, words] (path)}<option value={path}>{words}</option>{/each}
      </select>
    </label>
    {#if noUnit}
      <p class="wrong" transition:fold role="alert">{noUnit}</p>
    {/if}

    {#if lost}
      <p class="wrong" transition:fold>{lost}</p>
    {/if}
    {#if $draft.changed}
      <DraftBar
        what="The room unit was"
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
          <span class="sub">{loops.sub}</span>
        </span>
        <span class="chevron" aria-hidden="true">›</span>
      </a>
    </div>
  </section>
{/if}

<style>
  .card {
    max-width: 640px;
  }
  .loops {
    margin-bottom: -10px;
    border-top: 1px solid var(--line);
  }
  .wrong {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--wait);
  }
</style>
