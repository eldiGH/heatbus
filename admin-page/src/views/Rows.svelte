<!-- A list that moves rather than jumps: a new row grows in at its place, one gone closes up, and one that changed
     places glides there. The rows are drawn by `row`, and are divided as `.rows` in `app.css` says. -->
<script lang="ts" generics="T">
  import type { Snippet } from 'svelte';

  import { MOVE_MS, shifts } from '../lib/motion.ts';
  import { fold, lasting } from './moves.ts';

  let {
    items,
    key,
    row,
    label,
  }: {
    items: readonly T[];
    /** What tells one item from the others for as long as it is in the list. */
    key: (item: T) => string;
    row: Snippet<[T]>;
    /** The list's name for a screen reader, where nothing beside it says it. */
    label?: string;
  } = $props();

  let list: HTMLUListElement | undefined = $state();
  let before: readonly string[] = [];
  // Not `animate:`: it also undoes the push of a row growing in above, and takes one closing up out of the list at once.
  $effect(() => {
    const now = items.map(key);
    const was = before;
    before = now;
    if (was.length === now.length && was.every((other, i) => other === now[i])) return;
    if (!list) return;
    const easing = getComputedStyle(list).getPropertyValue('--ease');
    const rows = new Map([...list.children].map((li) => [li.getAttribute('data-key'), li]));
    for (const [name, by] of shifts(was, now, (one) => rows.get(one)?.getBoundingClientRect().height ?? 0)) {
      rows.get(name)?.animate([{ translate: `0 ${by}px` }, { translate: '0' }], {
        duration: lasting(MOVE_MS),
        easing,
      });
    }
  });
</script>

<ul bind:this={list} class="rows" aria-label={label}>
  {#each items as item (key(item))}
    <li data-key={key(item)} transition:fold>{@render row(item)}</li>
  {/each}
</ul>
