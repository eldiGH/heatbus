<!-- A temperature, or a share of the time, set by its two buttons, a half degree or a `step` a press, within its limits. `pending` marks a value asked
     for and not yet the room's. With `typing`, a press on the value makes it a field: a number typed there, to a tenth,
     is taken at Enter or as the field is left, and Escape leaves it as it was; nothing is taken once it is `disabled`.
     Left by a key, the field gives the keyboard's focus back to the value. As `what` changes, the value is another
     thing than it was and fades in anew, its buttons staying as they are. -->
<script lang="ts">
  import { tick } from 'svelte';

  import { STEP, stepped, typed } from '../lib/control.ts';
  import { degrees } from '../lib/format.ts';
  import { appear } from './moves.ts';

  let {
    value,
    min,
    max,
    label,
    step: by = STEP,
    words = degrees,
    pending = false,
    disabled = false,
    small = false,
    typing = false,
    what = null,
    onchange,
  }: {
    value: number;
    min: number;
    max: number;
    /** What it sets, for a screen reader: "Temperature". */
    label: string;
    /** How much a press changes it. */
    step?: number;
    /** How it reads. */
    words?: (value: number) => string;
    pending?: boolean;
    disabled?: boolean;
    small?: boolean;
    /** Whether the value can also be typed. */
    typing?: boolean;
    /** Which of several things the value is, where its meaning changes in place. */
    what?: unknown;
    onchange: (value: number) => void;
  } = $props();

  function step(steps: number) {
    const next = stepped(value, steps, min, max, by);
    if (next !== value) onchange(next);
  }

  /** What is typed in the value's place; `null` while it is not a field. */
  let text = $state<string | null>(null);
  let wrong = $derived(text !== null && text.trim() !== '' && typed(text, min, max) === null);

  /** Take what was typed, where it is a value; what is none stays for another try, or is dropped with `leave`. */
  function take(leave: boolean) {
    if (text === null) return;
    const next = typed(text, min, max);
    if (next === null && !leave && text.trim() !== '') return;
    text = null;
    if (!disabled && next !== null && next !== value) onchange(next);
  }

  /** The value's button, which takes the focus the field had where a key left it. */
  let button = $state<HTMLButtonElement>();
  async function key(event: KeyboardEvent) {
    if (event.key === 'Enter') take(false);
    else if (event.key === 'Escape') text = null;
    else return;
    // The key is the field's alone: Enter would press the button that takes the focus next.
    event.preventDefault();
    if (text !== null) return;
    await tick();
    button?.focus();
  }

  function focused(field: HTMLInputElement) {
    field.focus();
    field.select();
  }
</script>

<div class={{ stepper: true, small }} role="group" aria-label={label}>
  <button
    type="button"
    aria-label="Lower"
    disabled={disabled || value <= min}
    onclick={() => {
      step(-1);
    }}
  >
    −
  </button>
  {#if text !== null}
    <input
      class="figures"
      type="text"
      inputmode="decimal"
      autocomplete="off"
      aria-label="{label}, {words(min)} to {words(max)}"
      aria-invalid={wrong}
      bind:value={text}
      {@attach focused}
      onblur={() => {
        take(true);
      }}
      onkeydown={key}
    />
  {:else if typing && !disabled}
    <button
      type="button"
      class="value"
      aria-label="{words(value)}, type a value"
      bind:this={button}
      onclick={() => {
        text = String(value);
      }}
    >
      {#key what}
        <output class={{ figures: true, pending }} aria-live="polite" in:appear>{words(value)}</output>
      {/key}
    </button>
  {:else}
    {#key what}
      <output class={{ figures: true, pending }} aria-live="polite" in:appear>{words(value)}</output>
    {/key}
  {/if}
  <button
    type="button"
    aria-label="Raise"
    disabled={disabled || value >= max}
    onclick={() => {
      step(1);
    }}
  >
    +
  </button>
</div>

<style>
  .stepper {
    display: inline-flex;
    align-items: center;
    gap: 10px;
  }
  button:not(.value) {
    width: 44px;
    height: 44px;
    display: grid;
    place-items: center;
    font-size: 22px;
    line-height: 1;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 50%;
    cursor: pointer;
    touch-action: manipulation;
    transition:
      border-color var(--quick) var(--ease),
      transform var(--quick) var(--ease);
  }
  .value {
    padding: 0;
    color: inherit;
    font: inherit;
    background: none;
    border: 0;
    border-bottom: 1px dashed var(--faint);
    border-radius: 0;
    cursor: text;
  }
  /* As wide as where it is no button, so that typing moves nothing. */
  .value output {
    display: inline-block;
  }
  input {
    box-sizing: border-box;
    width: 3.4em;
    padding: 0;
    text-align: center;
    font: inherit;
    font-size: 26px;
    font-weight: 550;
    letter-spacing: -0.02em;
    color: var(--text);
    background: none;
    border: 0;
    border-bottom: 1px solid var(--warm);
    outline: none;
  }
  input[aria-invalid='true'] {
    border-bottom-color: var(--bad);
    color: var(--bad);
  }
  button:not(.value):hover:not(:disabled) {
    border-color: var(--faint);
  }
  button:not(.value):active:not(:disabled) {
    transform: scale(0.94);
  }
  button:not(.value):disabled {
    opacity: 0.4;
    cursor: default;
  }
  output {
    min-width: 3.4em;
    text-align: center;
    font-size: 26px;
    font-weight: 550;
    letter-spacing: -0.02em;
    transition: color var(--move) var(--ease);
  }
  output.pending {
    color: var(--warm);
  }
  .small {
    gap: 6px;
  }
  .small button:not(.value) {
    width: 32px;
    height: 32px;
    font-size: 17px;
  }
  .small input {
    width: 3.2em;
    font-size: inherit;
    letter-spacing: 0;
  }
  .small output {
    min-width: 3.2em;
    font-size: inherit;
    letter-spacing: 0;
  }
</style>
