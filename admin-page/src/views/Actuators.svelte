<!-- Which way the house's actuators work, in the settings (§6.2): every channel's but those a room sets to the other
     type (`Place.svelte`). A draft until saved (`lib/draft.ts`), as a wrong type turns the heating round. -->
<script lang="ts">
  import { fade } from 'svelte/transition';

  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { Draft } from '../lib/draft.ts';
  import type { ActuatorType } from '../lib/messages.ts';
  import { TYPES } from '../lib/place.ts';
  import DraftBar from './DraftBar.svelte';

  let {
    type,
    live,
    ask,
  }: {
    /** As the root tells it; `null` before it did. */
    type: ActuatorType | null;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const draft = new Draft<{ actuator_type: ActuatorType }>({
    after,
    taken: (form) => form,
    write: (change) => ask({ type: 'house_settings', ...change }),
  });
  $effect(() => {
    if (type) draft.feed({ actuator_type: type });
  });

  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
</script>

{#if form}
  <section class="card">
    <div class="card-top">
      <div>
        <div class="label">Actuators</div>
        <p class="hint">What the valves do without power. A channel set apart in its room is always the other type.</p>
      </div>
      {#if $draft.justSaved}
        <span class="saved" role="status" transition:fade={{ duration: 200 }}>Saved</span>
      {/if}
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
