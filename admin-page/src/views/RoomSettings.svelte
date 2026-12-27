<!-- A room's settings on its page (`lib/settings.ts`): its name, how low and how high it can be set, what a
     change at its wall does, and its condensation guard; on a duty cycle its name alone, as the rest is about its temperature. Changes are a draft until saved (`lib/draft.ts`). -->
<script lang="ts">
  import type { Drafts } from '../lib/drafts.ts';
  import { onDuty } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import { roomNameError, wallChoices, type RoomForm, wallEnd, wallRange } from '../lib/settings.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import Stepper from './Stepper.svelte';
  import { fold } from './moves.ts';

  let {
    zone,
    live,
    drafts,
  }: {
    zone: Zone;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  /** What any zone's limits lie within, °C (§9.3), and the most the guard's margin can be, K. */
  const LOWEST = 5;
  const HIGHEST = 30;
  const MOST_MARGIN = 10;

  // svelte-ignore state_referenced_locally
  const draft = drafts.room(zone.zone);

  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
  let wall = $derived(form ? wallRange(form) : null);
  let wrong = $derived(form ? roomNameError(form.name, zone) : null);
</script>

{#snippet temperature(
  named: string,
  label: string,
  value: number,
  min: number,
  max: number,
  change: (to: number) => Partial<RoomForm>,
)}
  <div class="setting">
    <span>{named}</span>
    <Stepper
      small
      {label}
      {value}
      {min}
      {max}
      disabled={locked}
      onchange={(to: number) => {
        draft.edit(change(to));
      }}
    />
  </div>
{/snippet}

{#if form && wall}
  <section class="card">
    <div class="card-top">
      <div class="label">Room settings</div>
      <Said sign={$draft.said} />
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
      <p class="wrong" transition:fold role="alert">{wrong}</p>
    {/if}

    {#if !onDuty(zone)}
      <div class="group" role="group" aria-labelledby="limits-{zone.zone}">
        <div class="group-name" id="limits-{zone.zone}">Temperature limits</div>
        <p class="hint">How low and how high the room can be set, here, by its week or at the wall.</p>
        {@render temperature('Lowest', 'Lowest setpoint', form.min, LOWEST, form.max, (min) => ({ min }))}
        {@render temperature('Highest', 'Highest setpoint', form.max, form.min, HIGHEST, (max) => ({ max }))}
      </div>

      <div class="group" role="group" aria-labelledby="wall-{zone.zone}">
        <div class="group-name" id="wall-{zone.zone}">At the wall</div>
        <p class="hint">What becomes of a temperature set on the room unit.</p>
        <label class="setting">
          <span>A change there</span>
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
          <p class="hint" transition:fold>Or at the week’s next change, where that comes sooner.</p>
        {/if}
        {@render temperature('Can set from', 'Lowest set at the wall', wall[0], form.min, wall[1], (to) =>
          wallEnd(form, 'wallMin', to),
        )}
        {@render temperature('To', 'Highest set at the wall', wall[1], wall[0], form.max, (to) =>
          wallEnd(form, 'wallMax', to),
        )}
      </div>

      <div class="group">
        <label class="setting">
          <span>
            <span class="group-name">Condensation guard</span>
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
          <div transition:fold>
            {@render temperature(
              'Keeps it above the dew point by',
              'Keeps it above the dew point by',
              form.guardMargin,
              0,
              MOST_MARGIN,
              (guardMargin) => ({ guardMargin }),
            )}
            {@render temperature(
              'But heats no higher than',
              'But heats no higher than',
              form.guardMax,
              LOWEST,
              HIGHEST,
              (guardMax) => ({ guardMax }),
            )}
            {#if form.guardMax > form.max}
              <p class="hint" transition:fold>Never above the highest setpoint, {form.max.toFixed(1)}°.</p>
            {/if}
          </div>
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
  /* The settings of one matter: a name over them, space and a line before the next, and no line between its rows. */
  .group {
    margin-top: 10px;
    padding-top: 14px;
    border-top: 1px solid var(--line);
  }
  .group-name {
    display: block;
    font-weight: 600;
  }
  .group > .hint {
    margin-bottom: 4px;
  }
  .group .setting {
    min-height: 44px;
    padding: 4px 0;
    border-top: 0;
  }
  .group .setting > span:first-child {
    color: var(--muted);
  }
  /* The guard's own row is its name, not one of its settings. */
  .group > .setting:first-child > span:first-child {
    color: inherit;
  }
  .group .setting:has(.group-name) {
    padding-top: 0;
    align-items: flex-start;
  }
  /* As wide as its longest choice, which a share of a phone's row cuts. */
  .setting > select.input {
    width: auto;
    flex: none;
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
