<!-- The levels of a week in a row, Normal first: each its colour, which chooses it to paint with where the week can be
     painted, and its temperature, which can be set where it is a room's; a week that rooms share has none, and its
     levels go by their numbers. -->
<script lang="ts">
  import { NORMAL, levelColour } from '../lib/week.ts';
  import Stepper from './Stepper.svelte';
  import { appear } from './moves.ts';

  let {
    normal,
    levels,
    brush,
    locked,
    min = 0,
    max = 0,
    full,
    onbrush,
    onset,
    onremove,
    onadd,
  }: {
    /** Normal's temperature in words; `null` where the week has none. */
    normal: string | null;
    /** The others: each its temperature, °C, `null` where the week has none, and whether it can be removed. */
    levels: readonly { level: number; value: number | null; removable: boolean }[];
    /** The level to paint with; `undefined` where nothing is painted. */
    brush?: number | null;
    /** Whether nothing can be changed now. */
    locked: boolean;
    /** The temperatures a level may have, °C. */
    min?: number;
    max?: number;
    /** Whether every level is in use, so that none can be added. */
    full: boolean;
    onbrush?: (level: number) => void;
    onset?: (level: number, value: number) => void;
    onremove?: (level: number) => void;
    /** Adds a level; where there is none, none can be added here. */
    onadd?: () => void;
  } = $props();
</script>

{#snippet swatch(level: number, label: string)}
  {#if brush === undefined}
    <span
      class={['swatch', 'shown', { normal: level === NORMAL }]}
      style:--level={levelColour(level)}
      aria-hidden="true"
    ></span>
  {:else}
    <button
      type="button"
      class={['swatch', { normal: level === NORMAL }]}
      style:--level={levelColour(level)}
      aria-label={label}
      aria-pressed={brush === level}
      disabled={locked}
      onclick={() => {
        onbrush?.(level);
      }}
    ></button>
  {/if}
{/snippet}

<ul aria-label="Levels">
  <li>
    {@render swatch(NORMAL, 'Normal: erase with it')}
    <span class="about">
      Normal {#if normal !== null}<span class="figures">{normal}</span>{/if}
    </span>
  </li>
  {#each levels as { level, value, removable } (level)}
    <li transition:appear>
      {@render swatch(level, `Level ${level}: paint with it`)}
      {#if value === null}
        <span class="about">Level {level}</span>
      {:else}
        <Stepper
          small
          typing
          label="Level {level}’s temperature"
          {value}
          {min}
          {max}
          disabled={locked}
          onchange={(to: number) => {
            onset?.(level, to);
          }}
        />
      {/if}
      {#if removable}
        <button
          type="button"
          class="remove"
          aria-label="Remove level {level}: its half hours become Normal"
          disabled={locked}
          onclick={() => {
            onremove?.(level);
          }}
        >
          ×
        </button>
      {/if}
    </li>
  {/each}
  {#if onadd}
    <li>
      <button type="button" class="button" disabled={locked || full} onclick={onadd}>Add a level</button>
    </li>
  {/if}
</ul>

<style>
  ul {
    margin: 14px 0 0;
    padding: 0;
    list-style: none;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 18px;
  }
  li {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .about {
    font-size: 13.5px;
    color: var(--muted);
  }
  .shown {
    cursor: default;
  }
  .remove {
    width: 32px;
    height: 32px;
    font-size: 18px;
    line-height: 1;
    color: var(--muted);
    background: none;
    border: 1px solid transparent;
    border-radius: 50%;
    cursor: pointer;
  }
  .remove:hover:not(:disabled) {
    color: var(--bad);
    border-color: var(--line);
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
