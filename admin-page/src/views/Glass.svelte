<!-- What every room unit's glass shows, in the settings: its language, the clock and the date, its colour
     (`lib/settings.ts`). Changes are a draft until saved (`lib/draft.ts`). -->
<script lang="ts">
  import { fade } from 'svelte/transition';

  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { Draft } from '../lib/draft.ts';
  import type { Glass } from '../lib/messages.ts';
  import { glassChoices } from '../lib/settings.ts';
  import DraftBar from './DraftBar.svelte';

  let {
    glass,
    live,
    ask,
  }: {
    /** As the root tells it; `null` before it did. */
    glass: Glass | null;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const NAMES: readonly (readonly [keyof Glass, string])[] = [
    ['language', 'Language'],
    ['clock_show', 'Clock'],
    ['time_format', 'Time'],
    ['date_format', 'Date'],
    ['accent', 'Accent colour'],
  ];

  const draft = new Draft<Glass>({
    after,
    taken: (form) => form,
    write: (change) => ask({ type: 'house_settings', ...change }),
  });
  $effect(() => {
    if (glass) draft.feed(glass);
  });

  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
  let choices = $derived(glassChoices(form?.language ?? ''));
</script>

{#if form}
  <section class="card">
    <div class="card-top">
      <div>
        <div class="label">Room units’ screens</div>
        <p class="hint">On every unit in the house.</p>
      </div>
      {#if $draft.justSaved}
        <span class="saved" role="status" transition:fade={{ duration: 200 }}>Saved</span>
      {/if}
    </div>

    {#each NAMES as [setting, name] (setting)}
      <label class="setting">
        <span>{name}</span>
        <select
          class="input"
          disabled={locked}
          value={form[setting]}
          onchange={(event) => {
            draft.edit({ [setting]: event.currentTarget.value });
          }}
        >
          {#each choices[setting] as [value, words] (value)}
            <option {value}>{words}</option>
          {/each}
        </select>
      </label>
    {/each}

    {#if $draft.changed}
      <DraftBar
        what="These settings were"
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
