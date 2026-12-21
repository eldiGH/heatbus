<!-- A room's settings on its page (`lib/settings.ts`): its name, how low and how high it can be set, what a
     change at its wall does, and its condensation guard. Changes are a draft until saved (`lib/draft.ts`). -->
<script lang="ts">
  import { fade, slide } from 'svelte/transition';

  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { Draft } from '../lib/draft.ts';
  import type { Zone } from '../lib/messages.ts';
  import { type RoomForm, roomForm, roomNameError, roomTaken, wallChoices, zoneSettings } from '../lib/settings.ts';
  import DraftBar from './DraftBar.svelte';
  import Stepper from './Stepper.svelte';

  let {
    zone,
    live,
    ask,
  }: {
    zone: Zone;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  /** What any zone's limits lie within, °C (§9.3), and the most the guard's margin can be, K. */
  const LOWEST = 5;
  const HIGHEST = 30;
  const MOST_MARGIN = 10;

  const draft = new Draft<RoomForm>({
    after,
    taken: roomTaken,
    write: (change) => ask(zoneSettings(zone.zone, change)),
  });
  $effect(() => {
    draft.feed(roomForm(zone));
  });

  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
  let wrong = $derived(form ? roomNameError(form.name, zone) : null);
</script>

{#snippet temperature(
  label: string,
  key: 'min' | 'max' | 'guardMargin' | 'guardMax',
  value: number,
  min: number,
  max: number,
)}
  <div class="setting">
    <span>{label}</span>
    <Stepper
      small
      {label}
      {value}
      {min}
      {max}
      disabled={locked}
      onchange={(to: number) => {
        draft.edit({ [key]: to });
      }}
    />
  </div>
{/snippet}

{#if form}
  <section class="card">
    <div class="card-top">
      <div class="label">Room settings</div>
      {#if $draft.justSaved}
        <span class="saved" role="status" transition:fade={{ duration: 200 }}>Saved</span>
      {/if}
    </div>

    <label class="setting">
      <span>Name</span>
      <input
        class="input"
        type="text"
        autocomplete="off"
        placeholder="Zone {zone.zone + 1}"
        aria-invalid={wrong !== null}
        disabled={locked}
        value={form.name}
        oninput={(event) => {
          draft.edit({ name: event.currentTarget.value });
        }}
      />
    </label>
    {#if wrong}
      <p class="wrong" role="alert">{wrong}</p>
    {/if}

    {@render temperature('Lowest setpoint', 'min', form.min, LOWEST, form.max)}
    {@render temperature('Highest setpoint', 'max', form.max, form.min, HIGHEST)}

    <label class="setting">
      <span>A change at the wall</span>
      <select
        class="input"
        disabled={locked}
        value={form.wallHold}
        onchange={(event) => {
          draft.edit({ wallHold: Number(event.currentTarget.value) });
        }}
      >
        {#each wallChoices(form.wallHold) as [seconds, words] (seconds)}
          <option value={seconds}>{words}</option>
        {/each}
      </select>
    </label>
    {#if form.wallHold > 0}
      <div class="more" transition:slide={{ duration: 200 }}>
        <label class="setting">
          <span>
            Can also be kept for good
            <span class="hint">Offers ∞ after the longest hold, at the wall.</span>
          </span>
          <input
            type="checkbox"
            role="switch"
            disabled={locked}
            checked={form.wallForever}
            onchange={(event) => {
              draft.edit({ wallForever: event.currentTarget.checked });
            }}
          />
        </label>
      </div>
    {/if}

    <label class="setting">
      <span>
        Condensation guard
        <span class="hint">Heats the room when its air is so damp that water could settle on cold surfaces.</span>
      </span>
      <input
        type="checkbox"
        role="switch"
        disabled={locked}
        checked={form.guard}
        onchange={(event) => {
          draft.edit({ guard: event.currentTarget.checked });
        }}
      />
    </label>
    {#if form.guard}
      <div class="more" transition:slide={{ duration: 200 }}>
        {@render temperature('Above the dew point by', 'guardMargin', form.guardMargin, 0, MOST_MARGIN)}
        {@render temperature('Heat for this up to', 'guardMax', form.guardMax, LOWEST, HIGHEST)}
        {#if form.guardMax > form.max}
          <p class="hint">Never above the highest setpoint, {form.max.toFixed(1)}°.</p>
        {/if}
      </div>
    {/if}

    {#if $draft.changed}
      <DraftBar
        what="These settings were"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        locked={locked || wrong !== null}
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
  .more {
    padding-left: 16px;
    border-left: 2px solid var(--line);
  }
  .more > .hint {
    margin-bottom: 8px;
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
