<!-- A room unit's sensors (`lib/unit.ts`): which it has and whether each works, with the calibration offset added to
     what it reads. After "Change" the offsets are a draft (`lib/draft.ts`), saved once the unit itself shows them. -->
<script lang="ts">
  import type { Drafts } from '../lib/drafts.ts';
  import type { Device } from '../lib/messages.ts';
  import {
    OFFSETS,
    type OffsetKey,
    type SensorRow,
    calibrates,
    offsetOf,
    offsetShown,
    offsetWords,
    sensorRows,
  } from '../lib/unit.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import { appear, fold } from './moves.ts';

  let {
    unit,
    live,
    drafts,
  }: {
    unit: Device;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const draft = drafts.calibration(unit.path);

  /** The dot beside a sensor's word, as a device's health has; one not fitted has none, as it is no fault. */
  const DOT: Readonly<Record<SensorRow['state'], 'ok' | 'wait' | null>> = {
    well: 'ok',
    failed: 'wait',
    doubted: 'wait',
    absent: null,
  };

  let opened = $state(false);
  /** What is typed into each field, until it is saved or dropped: it may be no offset yet. */
  let typed: Partial<Record<OffsetKey, string>> = $state({});
  let rows = $derived(sensorRows(unit.unit, unit.errors));
  let form = $derived($draft.shown);
  let editing = $derived(form !== null && (opened || $draft.changed || $draft.saving));
  let wrong = $derived((Object.keys(typed) as OffsetKey[]).filter((key) => offsetOf(key, typed[key] ?? '') === null));
  let locked = $derived(!live || unit.stale || $draft.saving);

  function type(key: OffsetKey, text: string) {
    typed[key] = text;
    const offset = offsetOf(key, text);
    if (offset !== null) draft.edit({ [key]: offset });
  }

  function close() {
    typed = {};
    opened = false;
  }

  async function save() {
    await draft.save();
    if (!$draft.changed) close();
  }
</script>

{#if rows}
  <section class="card sensors">
    <div class="card-top">
      <div class="label">Sensors</div>
      <div class="right">
        <Said sign={$draft.said} />
        {#if form && calibrates(rows) && !$draft.changed && wrong.length === 0}
          <button
            type="button"
            class="button"
            disabled={!editing && locked}
            onclick={() => {
              if (editing) close();
              else opened = true;
            }}
          >
            {editing ? 'Done' : 'Calibrate'}
          </button>
        {/if}
      </div>
    </div>

    {#if editing}
      <p class="hint" in:appear>
        {#if unit.stale}
          As it last told them: they can be set once it answers.
        {:else}
          An offset is added to what the sensor reads: one that reads 0.5 °C too warm takes −0.5.
        {/if}
      </p>
    {/if}
    <ul class="rows">
      {#each rows as { name, chip, state, words, offsets } (chip)}
        <li class={{ absent: state === 'absent' }}>
          <div class="sensor">
            <span class="what">
              <span class="name">{name}</span>
              <span class="sub">{chip}</span>
            </span>
            <span class={['state', state]}>
              {#if DOT[state]}<span class="dot {DOT[state]}" aria-hidden="true"></span>{/if}
              {words}
            </span>
          </div>
          {#if form && state !== 'absent'}
            {#each offsets as key (key)}
              {#if editing}
                <label class="setting" in:appear>
                  <span>
                    {OFFSETS[key].label} offset, {OFFSETS[key].unit}
                    {#if wrong.includes(key)}
                      <span class="hint wrong" transition:fold>
                        A number, at most {OFFSETS[key].limit} either way.
                      </span>
                    {/if}
                  </span>
                  <input
                    class="input figures"
                    type="text"
                    inputmode="text"
                    autocomplete="off"
                    aria-invalid={wrong.includes(key)}
                    disabled={locked}
                    value={typed[key] ?? offsetShown(key, form[key])}
                    oninput={(event) => {
                      type(key, event.currentTarget.value);
                    }}
                  />
                </label>
              {:else if form[key] !== 0}
                <div class="offset">{OFFSETS[key].label} offset: {offsetWords(key, form[key])}</div>
              {/if}
            {/each}
          {/if}
        </li>
      {/each}
    </ul>
    {#if $draft.changed || wrong.length > 0}
      <DraftBar
        what="An offset was"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        locked={locked || wrong.length > 0 || !$draft.changed}
        ondiscard={() => {
          draft.discard();
          close();
        }}
        onsave={save}
      />
    {/if}
  </section>
{/if}

<style>
  .right {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
  }
  .sensors > .hint {
    margin-top: 8px;
  }
  .rows {
    margin: 6px 0 -8px;
  }
  .rows > li {
    padding: 8px 0;
  }
  .sensor {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .absent .name,
  .state.absent {
    font-weight: 400;
    color: var(--muted);
  }
  .state {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13.5px;
    font-weight: 550;
  }
  .state.failed,
  .state.doubted,
  .wrong {
    color: var(--wait);
  }
  .offset {
    font-size: 13px;
    color: var(--muted);
  }
  .setting {
    min-height: 40px;
    padding: 4px 0;
  }
  .setting + .setting {
    border-top: none;
  }
  .setting > .input {
    width: 110px;
    text-align: right;
  }
  .setting .hint {
    display: block;
  }
</style>
