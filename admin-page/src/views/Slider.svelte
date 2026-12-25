<!-- A value set by dragging along a track (`lib/slider.ts`): a large change in one move, with a mouse or a finger. While
     it is dragged the value is only shown (`onmove`); it is set as the hand lets go (`onchange`), or by a key. A mouse
     may also press anywhere on the track, or just above or below it, but not on the limits written under it; a finger
     must take the thumb, so that one scrolling the page past it sets nothing. A drag that ends once it is `disabled`
     sets nothing. `mark` is a tick on the track: where the room is now. -->
<script lang="ts">
  import { STEP } from '../lib/control.ts';
  import { degrees } from '../lib/format.ts';
  import { fractionOf, keyed, valueAt } from '../lib/slider.ts';

  let {
    value,
    min,
    max,
    label,
    step = STEP,
    words = degrees,
    mark = null,
    pending = false,
    disabled = false,
    onmove,
    onchange,
  }: {
    value: number;
    min: number;
    max: number;
    /** What it sets, for a screen reader: "Temperature". */
    label: string;
    step?: number;
    /** How it reads. */
    words?: (value: number) => string;
    /** A value marked on the track; `null` for none. */
    mark?: number | null;
    pending?: boolean;
    disabled?: boolean;
    /** The value under the hand while it drags; `null` once it has let go. */
    onmove: (value: number | null) => void;
    onchange: (value: number) => void;
  } = $props();

  let track = $state<HTMLElement>();
  /** The value under the hand, while it drags. */
  let dragged = $state<number | null>(null);
  let shown = $derived(dragged ?? value);

  function at(event: PointerEvent): number {
    if (!track) return value;
    const { left, width } = track.getBoundingClientRect();
    return valueAt((event.clientX - left) / width, min, max, step);
  }

  function start(event: PointerEvent & { currentTarget: HTMLElement }, onThumb: boolean) {
    if (disabled || event.button !== 0 || (!onThumb && event.pointerType === 'touch')) return;
    event.preventDefault();
    event.stopPropagation();
    event.currentTarget.setPointerCapture(event.pointerId);
    // Taking the thumb moves nothing yet; a press on the track brings it there.
    dragged = onThumb ? value : at(event);
    onmove(dragged);
  }

  function move(event: PointerEvent) {
    if (dragged === null) return;
    dragged = at(event);
    onmove(dragged);
  }

  function end(set: boolean) {
    if (dragged === null) return;
    const to = dragged;
    dragged = null;
    onmove(null);
    if (set && !disabled && to !== value) onchange(to);
  }

  function key(event: KeyboardEvent) {
    if (disabled) return;
    const to = keyed(event.key, value, min, max, step);
    if (to === null) return;
    event.preventDefault();
    if (to !== value) onchange(to);
  }
</script>

<!-- The thumb is the slider, and takes the keys; the track only takes a mouse's press. A drag's moves and its end
     come here from either. -->
<div class={{ slider: true, disabled, dragging: dragged !== null }} style:--at="{fractionOf(shown, min, max) * 100}%">
  <div
    class="press"
    role="presentation"
    onpointerdown={(event) => {
      start(event, false);
    }}
    onpointermove={move}
    onpointerup={() => {
      end(true);
    }}
    onpointercancel={() => {
      end(false);
    }}
  >
    <div class="track" bind:this={track}>
      <div class="filled"></div>
      {#if mark !== null && mark >= min && mark <= max}
        <span class="mark" style:left="{fractionOf(mark, min, max) * 100}%"></span>
      {/if}
      <div
        class={{ thumb: true, pending }}
        role="slider"
        tabindex={disabled ? -1 : 0}
        aria-label={label}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={shown}
        aria-valuetext={words(shown)}
        aria-disabled={disabled}
        onpointerdown={(event) => {
          start(event, true);
        }}
        onkeydown={key}
      ></div>
    </div>
  </div>
  <div class="ends figures" aria-hidden="true"><span>{words(min)}</span><span>{words(max)}</span></div>
</div>

<style>
  .slider {
    /* The thumb's half: the track ends where the thumb's middle can go. */
    padding: 0 11px;
    user-select: none;
  }
  .slider.disabled {
    opacity: 0.5;
  }
  /* What a mouse may press: the track with the room above and below it. */
  .press {
    padding: 13px 0;
    cursor: pointer;
  }
  .disabled .press {
    cursor: default;
  }
  .track {
    position: relative;
    height: 6px;
    background: var(--line);
    border-radius: 999px;
  }
  .filled {
    position: absolute;
    inset: 0 auto 0 0;
    width: var(--at);
    background: color-mix(in srgb, var(--warm) 55%, var(--line));
    border-radius: 999px;
  }
  .mark {
    position: absolute;
    top: -4px;
    bottom: -4px;
    width: 2px;
    translate: -50% 0;
    background: var(--text);
    border-radius: 1px;
    opacity: 0.55;
  }
  .thumb {
    position: absolute;
    top: 50%;
    left: var(--at);
    width: 22px;
    height: 22px;
    translate: -50% -50%;
    background: var(--surface);
    border: 2px solid var(--warm);
    border-radius: 50%;
    box-shadow: var(--shadow);
    cursor: grab;
    /* A finger drags it sideways; up and down still scrolls the page. */
    touch-action: pan-y;
    transition:
      scale var(--quick) var(--ease),
      background var(--move) var(--ease);
  }
  /* A finger's target, larger than what is seen. */
  .thumb::before {
    content: '';
    position: absolute;
    inset: -12px;
    border-radius: 50%;
  }
  .thumb.pending,
  .dragging .thumb {
    background: var(--warm);
  }
  .dragging .thumb {
    scale: 1.15;
    cursor: grabbing;
  }
  .disabled .thumb {
    cursor: default;
  }
  /* Between the track's places while it is not dragged, as a value set elsewhere moves it. */
  .slider:not(.dragging) .thumb,
  .slider:not(.dragging) .filled {
    transition:
      left var(--move) var(--ease),
      width var(--move) var(--ease),
      background var(--move) var(--ease);
  }
  .ends {
    display: flex;
    justify-content: space-between;
    margin: 0 -11px;
    font-size: 12px;
    color: var(--muted);
  }
</style>
