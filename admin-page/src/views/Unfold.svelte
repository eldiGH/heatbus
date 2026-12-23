<!-- A button that grows into what it opens, a small form, and closes back into the button: one box whose size moves
     from the one to the other, so nothing is taken away and put in its place. The page follows it where it grows past
     the window's end, and the form's first field is where one types next. -->
<script lang="ts">
  import { type Snippet, tick } from 'svelte';

  import { MOVE_MS } from '../lib/motion.ts';
  import { follow, reveal } from './follow.ts';
  import { appear, lasting } from './moves.ts';

  let {
    label,
    disabled = false,
    onopen,
    children,
  }: {
    /** What the button says. */
    label: string;
    disabled?: boolean;
    /** Called as it opens, before its form shows. */
    onopen?: () => void;
    /** The form; its `close` closes it back into the button. */
    children: Snippet<[close: () => void]>;
  } = $props();

  /** `--ease`, as the Web Animations API takes it. */
  const EASE = 'cubic-bezier(0.33, 1, 0.68, 1)';

  let open = $state(false);
  let box = $state<HTMLElement>();

  /** The box's size and corners now, as a keyframe: a pill's corners are half its height. */
  function shape(of: HTMLElement): Keyframe {
    const { width, height } = of.getBoundingClientRect();
    const radius = Math.min(parseFloat(getComputedStyle(of).borderRadius) || 0, height / 2);
    return { width: `${width}px`, height: `${height}px`, borderRadius: `${radius}px` };
  }

  async function turn(to: boolean) {
    if (!box || open === to) return;
    const of = box;
    const from = shape(of);
    if (to) onopen?.();
    open = to;
    await tick();
    // Where one types on the glass, the focus waits for the move's end and lets the browser scroll: the keyboard then
    // pushes the page up with the whole form above it, as on a tap of one's own.
    const touch = matchMedia('(pointer: coarse)').matches;
    const field = to ? of.querySelector('input') : null;
    if (!touch) field?.focus({ preventScroll: true });
    const ms = lasting(MOVE_MS);
    if (ms === 0) {
      if (to) reveal(of);
      if (touch) field?.focus();
      return;
    }
    // What is inside keeps the width it ends with, so its lines do not break anew at every step.
    const inside = of.firstElementChild instanceof HTMLElement ? of.firstElementChild : null;
    if (inside) inside.style.width = `${inside.getBoundingClientRect().width}px`;
    of.style.overflow = 'hidden';
    const moving = of.animate([from, shape(of)], { duration: ms, easing: EASE });
    if (to) follow(of, ms);
    await moving.finished.catch(() => undefined);
    of.style.overflow = '';
    if (inside) inside.style.width = '';
    if (touch && open) field?.focus();
  }
</script>

<div class={{ box: true, open }} bind:this={box}>
  {#if open}
    <div class="inside" in:appear>{@render children(() => void turn(false))}</div>
  {:else}
    <button type="button" class="opener" {disabled} onclick={() => void turn(true)} in:appear>{label}</button>
  {/if}
</div>

<style>
  .box {
    width: fit-content;
    max-width: 100%;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 999px;
    transition: border-color var(--quick) var(--ease);
  }
  .box:not(.open):hover:has(:enabled) {
    border-color: var(--faint);
  }
  .box.open {
    width: 480px;
    border-radius: var(--radius);
    box-shadow: var(--shadow);
  }
  .opener {
    padding: 6px 12px;
    font-size: 13.5px;
    font-weight: 550;
    white-space: nowrap;
    background: none;
    border: 0;
    border-radius: 999px;
    cursor: pointer;
    touch-action: manipulation;
  }
  .opener:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .inside {
    padding: 22px 24px;
  }
</style>
