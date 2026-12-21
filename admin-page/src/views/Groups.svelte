<!-- The rooms' groups in the settings (`lib/layout.ts`): the house's own, kept on the root, as the rooms' overview
     shows them. Each group has its name and its rooms in order; groups and rooms move by buttons, which a finger, a
     mouse and the keyboard all have. Changes are a draft until saved, and the whole is then sent at once. -->
<script lang="ts">
  import { tick } from 'svelte';

  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { zoneName } from '../lib/format.ts';
  import { ungrouped } from '../lib/groups.ts';
  import {
    GROUPS,
    LayoutEditor,
    type RoomGroup,
    groupMoved,
    nameError,
    renamed,
    sound,
    withGroup,
    withoutGroup,
    zoneMoved,
    zonePut,
  } from '../lib/layout.ts';
  import type { Zone } from '../lib/messages.ts';
  import type { House } from '../lib/tree.ts';
  import DraftBar from './DraftBar.svelte';
  import { appear, fold } from './moves.ts';
  import Rows from './Rows.svelte';

  let {
    house,
    live,
    ask,
  }: {
    house: House;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const editor = new LayoutEditor({ after, write: (layout) => ask({ type: 'layout', layout }) });
  // Until the feed's first pass is over, not every room is told: a group would seem to lose the others.
  let told = $derived(house.confirming === null);
  $effect(() => {
    if (told && house.layout) editor.feed(house.layout, new Set(house.zones.keys()));
  });

  /** The layout shown: as edited, else as the root holds it. */
  let layout = $derived($editor.draft ?? $editor.saved);
  let rest = $derived(layout ? ungrouped(house.zones, layout) : []);
  let locked = $derived(!live || !told || $editor.saving);

  /** A group's rooms, in their order. */
  function rooms(group: RoomGroup): Zone[] {
    return group.zones.flatMap((k) => house.zones.get(k) ?? []);
  }

  let card = $state<HTMLElement>();

  async function add() {
    if (!layout) return;
    editor.edit(withGroup(layout));
    await tick();
    [...(card?.querySelectorAll<HTMLInputElement>('input') ?? [])].at(-1)?.focus();
  }

  /** Put `zone` in the group a select names, -1 for none. */
  function put(zone: number, event: Event) {
    const g = Number((event.currentTarget as HTMLSelectElement).value);
    if (layout) editor.edit(zonePut(layout, zone, g === -1 ? null : g));
  }
</script>

{#snippet move(what: string, first: boolean, last: boolean, go: (by: -1 | 1) => void)}
  <button
    type="button"
    class="tool"
    aria-label="Move {what} up"
    disabled={locked || first}
    onclick={() => {
      go(-1);
    }}
  >
    ↑
  </button>
  <button
    type="button"
    class="tool"
    aria-label="Move {what} down"
    disabled={locked || last}
    onclick={() => {
      go(1);
    }}
  >
    ↓
  </button>
{/snippet}

{#snippet choice(zone: Zone, g: number)}
  <select
    aria-label="Group of {zoneName(zone)}"
    disabled={locked}
    value={g}
    onchange={(event) => {
      put(zone.zone, event);
    }}
  >
    <option value={-1}>No group</option>
    {#each layout ?? [] as group, i (i)}
      <option value={i}>{group.name.trim() || `Group ${i + 1}`}</option>
    {/each}
  </select>
{/snippet}

{#if layout}
  <section class="card" bind:this={card}>
    <div class="card-top">
      <div>
        <div class="label">Groups of rooms</div>
        <p class="hint">
          {#if layout.length === 0}
            The rooms are shown by the coordinator each one hangs on. Groups of your own, such as floors, replace that
            in every browser.
          {:else}
            How Rooms shows them, in every browser.
          {/if}
        </p>
      </div>
      {#if $editor.justSaved}
        <span class="saved" role="status" transition:appear>Saved</span>
      {/if}
    </div>

    {#each layout as group, g (g)}
      <div class="group" role="group" aria-label={group.name || `Group ${g + 1}`} transition:fold>
        <div class="head">
          <input
            type="text"
            aria-label="The group's name"
            aria-invalid={nameError(group.name) !== null}
            placeholder="Its name, such as Ground floor"
            autocomplete="off"
            disabled={locked}
            value={group.name}
            oninput={(event) => {
              editor.edit(renamed(layout, g, event.currentTarget.value));
            }}
          />
          {@render move('the group', g === 0, g === layout.length - 1, (by) => {
            editor.edit(groupMoved(layout, g, by));
          })}
          <button
            type="button"
            class="tool remove"
            aria-label="Remove the group {group.name}"
            disabled={locked}
            onclick={() => {
              editor.edit(withoutGroup(layout, g));
            }}
          >
            ×
          </button>
        </div>
        {#if nameError(group.name)}
          <p class="wrong" transition:fold>{nameError(group.name)}</p>
        {/if}
        <Rows items={rooms(group)} key={({ zone }: Zone) => String(zone)}>
          {#snippet row(zone: Zone)}
            <div class="row">
              <span class="room">{zoneName(zone)}</span>
              {@render choice(zone, g)}
              {@render move(zoneName(zone), rooms(group)[0] === zone, rooms(group).at(-1) === zone, (by) => {
                editor.edit(zoneMoved(layout, zone.zone, by));
              })}
            </div>
          {/snippet}
        </Rows>
        {#if rooms(group).length === 0}
          <p class="hint" transition:fold>No rooms yet: choose this group beside a room.</p>
        {/if}
      </div>
    {/each}

    {#if layout.length > 0 && rest.length > 0}
      <div class="group" transition:fold role="group" aria-label="Not in a group">
        <div class="name">Not in a group</div>
        <Rows items={rest} key={({ zone }: Zone) => String(zone)}>
          {#snippet row(zone: Zone)}
            <div class="row">
              <span class="room">{zoneName(zone)}</span>
              {@render choice(zone, -1)}
            </div>
          {/snippet}
        </Rows>
      </div>
    {/if}

    <div class="add">
      <button type="button" class="button" disabled={locked || layout.length >= GROUPS} onclick={add}>
        Add a group
      </button>
      {#if layout.length >= GROUPS}
        <span class="hint">{GROUPS} groups are the most.</span>
      {/if}
    </div>

    {#if $editor.draft}
      <DraftBar
        what="The groups were"
        overtaken={$editor.overtaken}
        error={$editor.error}
        saving={$editor.saving}
        locked={locked || !sound($editor.draft)}
        ondiscard={() => {
          editor.discard();
        }}
        onsave={() => editor.save()}
      />
    {/if}
  </section>
{/if}

<style>
  .card {
    max-width: 640px;
  }
  .group {
    margin-top: 14px;
    padding: 12px 14px;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-small);
  }
  .head,
  .row {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .head input {
    flex: 1;
    min-width: 0;
    margin-right: 4px;
    padding: 7px 10px;
    font-weight: 600;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 8px;
  }
  .wrong {
    margin: 6px 0 0;
    font-size: 13px;
    color: var(--wait);
  }
  .group > :global(.rows) {
    margin-top: 8px;
  }
  .row {
    min-height: 40px;
  }
  .room {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  select {
    max-width: 45%;
    padding: 5px 8px;
    font: inherit;
    font-size: 13.5px;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 8px;
  }
  .tool {
    flex: none;
    width: 32px;
    height: 32px;
    font-size: 16px;
    line-height: 1;
    color: var(--muted);
    background: none;
    border: 1px solid transparent;
    border-radius: 50%;
    cursor: pointer;
    touch-action: manipulation;
  }
  .tool:hover:not(:disabled) {
    color: var(--text);
    border-color: var(--line);
  }
  .remove:hover:not(:disabled) {
    color: var(--bad);
  }
  button:disabled,
  select:disabled,
  input:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .add {
    margin-top: 14px;
    display: flex;
    align-items: center;
    gap: 10px;
  }
  /* Beside the buttons a phone leaves a name no room: it takes a line of its own. */
  @media (width < 560px) {
    .head,
    .row:has(.tool) {
      flex-wrap: wrap;
      justify-content: flex-end;
      padding: 6px 0;
    }
    .head {
      padding-top: 0;
    }
    .head input,
    .row:has(.tool) .room {
      flex-basis: 100%;
      margin-right: 0;
    }
    .row:has(.tool) select {
      flex: 1;
      max-width: none;
    }
  }
</style>
