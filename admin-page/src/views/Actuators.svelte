<!-- Which way the house's actuators work, in the settings (§6.2): every channel's but those set to the other
     type (`Manifold.svelte`). A draft until saved (`lib/draft.ts`), as a wrong type turns the heating round. -->
<script lang="ts">
  import type { Drafts } from '../lib/drafts.ts';
  import { TYPES } from '../lib/manifold.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';

  let {
    live,
    drafts,
  }: {
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const draft = drafts.actuators();

  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
</script>

{#if form}
  <section class="card">
    <div class="card-top">
      <div>
        <div class="label">Actuators</div>
        <p class="hint">
          What the valves do without power. A channel set apart on its coordinator’s page is always the other type.
        </p>
      </div>
      <Said sign={$draft.said} />
    </div>

    <label class="setting">
      <span>Type</span>
      <select
        class="input"
        disabled={locked}
        value={form.actuator_type}
        onchange={(event) => {
          const chosen = TYPES.find(([value]) => value === event.currentTarget.value);
          if (chosen) draft.edit({ actuator_type: chosen[0] });
        }}
      >
        {#each TYPES as [value, words] (value)}<option {value}>{words}</option>{/each}
      </select>
    </label>

    {#if $draft.changed}
      <DraftBar
        what="The type was"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        {locked}
        ondiscard={() => {
          draft.discard();
        }}
        onsave={() => draft.save()}
      />
    {/if}
  </section>
{/if}

<style>
  .card {
    max-width: 640px;
  }
</style>
