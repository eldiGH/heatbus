<!-- The house's time zone, in the settings (`lib/timezone.ts`): one by name, or any other by its offset and when its
     summer time starts and ends. Changes are a draft until saved (`lib/draft.ts`). -->
<script lang="ts">
  import { fade, slide } from 'svelte/transition';

  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { Draft } from '../lib/draft.ts';
  import type { TimeZone } from '../lib/messages.ts';
  import {
    type Day,
    NAMES,
    clockMinutes,
    clockText,
    dayOf,
    dayValue,
    nameOf,
    named,
    offsetText,
    offsets,
    savings,
  } from '../lib/timezone.ts';
  import DraftBar from './DraftBar.svelte';

  let {
    timeZone,
    live,
    ask,
  }: {
    /** As the root tells it; `null` before it did. */
    timeZone: TimeZone | null;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const WEEKS = ['first', 'second', 'third', 'fourth', 'last'];
  const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
  const MONTHS = [
    'January',
    'February',
    'March',
    'April',
    'May',
    'June',
    'July',
    'August',
    'September',
    'October',
    'November',
    'December',
  ];

  const draft = new Draft<TimeZone>({
    after,
    taken: (form) => form,
    write: (change) => ask({ type: 'house_settings', ...change }),
  });
  $effect(() => {
    if (timeZone) draft.feed(timeZone);
  });

  /** "Another" was chosen: its fields are shown even where they are a named one's. */
  let another = $state(false);

  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
  let name = $derived(form && !another ? nameOf(form) : null);

  function choose(chosen: string) {
    another = chosen === '';
    draft.edit(named(chosen));
  }

  /** Send the changes; once they are taken, a named one's are shown by its name again. */
  async function save() {
    await draft.save();
    if ($draft.error === null) another = false;
  }

  /** Change part of the day summer time starts or ends. */
  function move(key: 'dst_start' | 'dst_end', change: Partial<Day>) {
    if (form) draft.edit({ [key]: dayValue({ ...dayOf(form[key]), ...change }) });
  }
</script>

{#snippet transition(
  label: string,
  day: 'dst_start' | 'dst_end',
  time: 'dst_start_time' | 'dst_end_time',
  zone: TimeZone,
)}
  <div class="setting" role="group" aria-label="{label} summer time">
    <span>{label}</span>
    <span class="day">
      <select
        class="input"
        aria-label="Which week"
        disabled={locked}
        value={dayOf(zone[day]).week}
        onchange={(event) => {
          move(day, { week: Number(event.currentTarget.value) });
        }}
      >
        {#each WEEKS as words, i (words)}<option value={i + 1}>{words}</option>{/each}
      </select>
      <select
        class="input"
        aria-label="Weekday"
        disabled={locked}
        value={dayOf(zone[day]).weekday}
        onchange={(event) => {
          move(day, { weekday: Number(event.currentTarget.value) });
        }}
      >
        {#each WEEKDAYS as words, i (words)}<option value={i}>{words}</option>{/each}
      </select>
      <select
        class="input"
        aria-label="Month"
        disabled={locked}
        value={dayOf(zone[day]).month}
        onchange={(event) => {
          move(day, { month: Number(event.currentTarget.value) });
        }}
      >
        {#each MONTHS as words, i (words)}<option value={i + 1}>{words}</option>{/each}
      </select>
      <input
        class="input"
        type="time"
        aria-label="Time"
        required
        disabled={locked}
        value={clockText(zone[time])}
        onchange={(event) => {
          const minutes = clockMinutes(event.currentTarget.value);
          if (minutes === null) event.currentTarget.value = clockText(zone[time]);
          else draft.edit({ [time]: minutes });
        }}
      />
    </span>
  </div>
{/snippet}

{#if form}
  <section class="card">
    <div class="card-top">
      <div>
        <div class="label">Time zone</div>
        <p class="hint">The rooms’ weeks and the clocks on the units follow it.</p>
      </div>
      {#if $draft.justSaved}
        <span class="saved" role="status" transition:fade={{ duration: 200 }}>Saved</span>
      {/if}
    </div>

    <label class="setting">
      <span>Time zone</span>
      <select
        class="input"
        disabled={locked}
        value={name ?? ''}
        onchange={(event) => {
          choose(event.currentTarget.value);
        }}
      >
        {#each NAMES as words (words)}<option value={words}>{words}</option>{/each}
        <option value="">Another</option>
      </select>
    </label>

    {#if name === null}
      <div transition:slide={{ duration: 200 }}>
        <label class="setting">
          <span>Standard time</span>
          <select
            class="input"
            disabled={locked}
            value={form.tz_offset}
            onchange={(event) => {
              draft.edit({ tz_offset: Number(event.currentTarget.value) });
            }}
          >
            {#each offsets(form.tz_offset) as minutes (minutes)}
              <option value={minutes}>{offsetText(minutes)}</option>
            {/each}
          </select>
        </label>
        <label class="setting">
          <span>Summer time</span>
          <select
            class="input"
            disabled={locked}
            value={form.dst_save}
            onchange={(event) => {
              draft.edit({ dst_save: Number(event.currentTarget.value) });
            }}
          >
            <option value={0}>None</option>
            {#each savings(form.dst_save) as minutes (minutes)}
              <option value={minutes}>Adds {minutes} min</option>
            {/each}
          </select>
        </label>
        {#if form.dst_save > 0}
          <div transition:slide={{ duration: 200 }}>
            {@render transition('Starts', 'dst_start', 'dst_start_time', form)}
            {@render transition('Ends', 'dst_end', 'dst_end_time', form)}
          </div>
        {/if}
      </div>
    {/if}

    {#if $draft.changed}
      <DraftBar
        what="The time zone was"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        {locked}
        ondiscard={() => {
          another = false;
          draft.discard();
        }}
        onsave={save}
      />
    {/if}
  </section>
{/if}

<style>
  .card {
    max-width: 640px;
  }
  .day {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
  }
</style>
