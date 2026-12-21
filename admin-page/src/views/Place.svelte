<!-- Where a room is, on its page (`lib/place.ts`): its room unit; and its loops, the coordinator and the actuator
     channels they are on, which way each one's actuators work, and their length. Changes are a draft until saved
     (`lib/draft.ts`), and what they take from another room is said first. -->
<script lang="ts">
  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { Draft } from '../lib/draft.ts';
  import type { Zone } from '../lib/messages.ts';
  import {
    type PlaceForm,
    TYPES,
    boardChoices,
    channelChoices,
    chooseBoard,
    chooseChannel,
    chooseType,
    loopsError,
    losses,
    placeForm,
    placeSettings,
    placeTaken,
    typeOf,
    unitChoices,
    unitError,
  } from '../lib/place.ts';
  import type { House } from '../lib/tree.ts';
  import DraftBar from './DraftBar.svelte';
  import { appear, fold } from './moves.ts';

  let {
    zone,
    house,
    live,
    ask,
  }: {
    zone: Zone;
    house: House;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const draft = new Draft<PlaceForm>({
    after,
    taken: placeTaken,
    write: (change) => ask(placeSettings(zone.zone, change)),
  });
  $effect(() => {
    draft.feed(placeForm(zone));
  });

  /** Which way the house's actuators work. */
  let type = $derived(house.actuators);
  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
  let noUnit = $derived(form && unitError(house, zone, form.unit));
  let noLength = $derived(form && loopsError(form.loops));
  let channels = $derived(form ? channelChoices(house, zone, form) : []);
  let lost = $derived(form && $draft.changed ? losses(house, zone, form) : []);
</script>

{#if form && type}
  <section class="card">
    <div class="card-top">
      <div class="label">Room unit and loops</div>
      {#if $draft.justSaved}
        <span class="saved" role="status" transition:appear>Saved</span>
      {/if}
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

    <label class="setting">
      <span>Its loops are on</span>
      <select
        class="input"
        disabled={locked}
        value={form.board}
        onchange={(event) => {
          draft.edit(chooseBoard(zone, event.currentTarget.value));
        }}
      >
        {#each boardChoices(house, form.board) as [path, words] (path)}<option value={path}>{words}</option>{/each}
      </select>
    </label>

    <div class="channels" role="group" aria-label="Actuator channels">
      {#each channels as { channel, chosen, taken } (channel)}
        <button
          type="button"
          aria-pressed={chosen}
          aria-label="Channel {channel + 1}{taken === null ? '' : `, ${taken}’s now`}"
          disabled={locked}
          onclick={() => {
            draft.edit(chooseChannel(form, channel, !chosen));
          }}
        >
          <span class="number figures">{channel + 1}</span>
          <span class="whose">{taken ?? (chosen ? 'This room' : 'Free')}</span>
        </button>
      {:else}
        <p class="hint" transition:fold>This coordinator has no actuator channels.</p>
      {/each}
    </div>

    {#each channels.filter(({ chosen }) => chosen) as { channel } (channel)}
      <label class="setting" transition:fold>
        <span>Actuators on channel {channel + 1}</span>
        <select
          class="input"
          disabled={locked}
          value={typeOf(form, channel, type)}
          onchange={(event) => {
            const to = TYPES.find(([value]) => value === event.currentTarget.value);
            if (to) draft.edit(chooseType(form, channel, to[0], type));
          }}
        >
          {#each TYPES as [value, words] (value)}<option {value}>{words}</option>{/each}
        </select>
      </label>
    {/each}

    <label class="setting">
      <span>
        Loops’ length, m
        <span class="hint">All of them together, for the least length a manifold keeps open.</span>
      </span>
      <input
        class="input length"
        type="text"
        inputmode="decimal"
        autocomplete="off"
        placeholder="Not known"
        aria-invalid={noLength !== null}
        disabled={locked}
        value={form.loops}
        oninput={(event) => {
          draft.edit({ loops: event.currentTarget.value });
        }}
      />
    </label>
    {#if noLength}
      <p class="wrong" transition:fold role="alert">{noLength}</p>
    {/if}

    {#each lost as words (words)}
      <p class="wrong" transition:fold>{words}</p>
    {/each}
    {#if $draft.changed}
      <DraftBar
        what="The unit or the loops were"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        locked={locked || noUnit !== null || noLength !== null}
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
  .setting .hint {
    display: block;
  }
  .setting > .length {
    width: 110px;
    flex: none;
  }
  .channels {
    padding: 4px 0 12px;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(88px, 1fr));
    gap: 8px;
  }
  .channels button {
    min-width: 0;
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    text-align: left;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-small);
    cursor: pointer;
    touch-action: manipulation;
    transition:
      background var(--quick) var(--ease),
      border-color var(--quick) var(--ease);
  }
  .channels button:hover:not(:disabled) {
    border-color: var(--faint);
  }
  .channels button[aria-pressed='true'] {
    background: color-mix(in srgb, var(--warm) 12%, transparent);
    border-color: var(--warm);
  }
  .channels button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .number {
    font-weight: 600;
  }
  .whose {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 12px;
    color: var(--muted);
  }
  .wrong {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--wait);
  }
</style>
