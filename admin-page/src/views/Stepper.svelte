<!-- A temperature, or a share of the time, set by its two buttons, a half degree or a `step` a press, within its limits. `pending` marks a value asked
     for and not yet the room's. -->
<script lang="ts">
  import { STEP, stepped } from '../lib/control.ts';
  import { degrees } from '../lib/format.ts';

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
    onchange: (value: number) => void;
  } = $props();

  function step(steps: number) {
    const next = stepped(value, steps, min, max, by);
    if (next !== value) onchange(next);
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
  <output class={{ figures: true, pending }} aria-live="polite">{words(value)}</output>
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
  button {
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
  button:hover:not(:disabled) {
    border-color: var(--faint);
  }
  button:active:not(:disabled) {
    transform: scale(0.94);
  }
  button:disabled {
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
  .small button {
    width: 32px;
    height: 32px;
    font-size: 17px;
  }
  .small output {
    min-width: 3.2em;
    font-size: inherit;
    letter-spacing: 0;
  }
</style>
