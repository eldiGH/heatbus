<!-- The rooms' groups in the settings (`lib/layout.ts`): the house's own, kept on the root, as the rooms' overview
     shows them. Each group has its name and its rooms in order; groups and rooms move by buttons, which a finger, a
     mouse and the keyboard all have. Changes are a draft until saved, and the whole is then sent at once. -->
<script lang="ts">
  import { tick } from 'svelte';
  import { flip } from 'svelte/animate';
  import { fade, slide } from 'svelte/transition';

  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { zoneName } from '../lib/format.ts';
  import { ungrouped } from '../lib/groups.ts';
  import {
    GROUPS,
    LayoutEditor,
    type RoomGroup,
    groupMoved,
    nameError,
    only,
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
    if (told && house.layout) editor.feed(only(house.layout, new Set(house.zones.keys())));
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
    <div class="top">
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
        <span class="saved" role="status" transition:fade={{ duration: 200 }}>Saved</span>
      {/if}
    </div>

    {#each layout as group, g (g)}
      <div class="group" role="group" aria-label={group.name || `Group ${g + 1}`} transition:slide={{ duration: 200 }}>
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
          <p class="wrong">{nameError(group.name)}</p>
        {/if}
        <ul>
          {#each rooms(group) as zone, i (zone.zone)}
            <li animate:flip={{ duration: 200 }}>
              <span class="room">{zoneName(zone)}</span>
              {@render choice(zone, g)}
              {@render move(zoneName(zone), i === 0, i === rooms(group).length - 1, (by) => {
                editor.edit(zoneMoved(layout, zone.zone, by));
              })}
            </li>
          {:else}
            <li class="hint">No rooms yet: choose this group beside a room.</li>
          {/each}
        </ul>
      </div>
    {/each}

    {#if layout.length > 0 && rest.length > 0}
      <div class="group" role="group" aria-label="Not in a group">
        <div class="name">Not in a group</div>
        <ul>
          {#each rest as zone (zone.zone)}
            <li>
              <span class="room">{zoneName(zone)}</span>
              {@render choice(zone, -1)}
            </li>
          {/each}
        </ul>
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
  .top {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }
  .group {
    margin-top: 14px;
    padding: 12px 14px;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-small);
  }
  .head,
  li {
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
  ul {
    margin: 8px 0 0;
    padding: 0;
    list-style: none;
  }
  li {
    min-height: 40px;
  }
  li + li {
    border-top: 1px solid var(--line);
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
    li:has(.tool) {
      flex-wrap: wrap;
      justify-content: flex-end;
      padding: 6px 0;
    }
    .head {
      padding-top: 0;
    }
    .head input,
    li:has(.tool) .room {
      flex-basis: 100%;
      margin-right: 0;
    }
    li:has(.tool) select {
      flex: 1;
      max-width: none;
    }
  }
</style>
