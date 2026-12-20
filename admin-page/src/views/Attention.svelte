<!-- What in the house wants a look, worst first, each line leading to its page; one quiet line while all is well,
     and the notes folded under it. -->
<script lang="ts">
  import { flip } from 'svelte/animate';
  import { fade } from 'svelte/transition';

  import type { Item } from '../lib/attention.ts';
  import { href } from '../lib/route.ts';

  let { items }: { items: readonly Item[] } = $props();

  /** What is wrong now, shown outright; what is only to be known or set up waits folded, so it never pushes the
      rooms down the page. */
  let urgent = $derived(items.filter((item) => item.severity !== 'note'));
  let notes = $derived(items.filter((item) => item.severity === 'note'));
</script>

{#snippet row(item: Item)}
  <a class="row-link" href={href(item.route)}>
    <span class="dot {item.severity}" aria-hidden="true"></span>
    <span class="said">
      <strong>{item.about}</strong>
      <span class="text">{item.text}</span>
    </span>
    <span class="chevron" aria-hidden="true">›</span>
  </a>
{/snippet}

{#if urgent.length === 0}
  <p class="well" in:fade>
    <span class="dot ok" aria-hidden="true"></span>
    All is well
  </p>
{:else}
  <section class="card" aria-label="What wants a look" in:fade>
    <ul class="rows">
      {#each urgent as item (href(item.route) + item.text)}
        <li animate:flip={{ duration: 300 }} in:fade={{ duration: 250 }}>{@render row(item)}</li>
      {/each}
    </ul>
  </section>
{/if}

{#if notes.length > 0}
  <details in:fade>
    <summary>{notes.length} {notes.length === 1 ? 'note' : 'notes'}</summary>
    <ul class="rows">
      {#each notes as item (href(item.route) + item.text)}
        <li>{@render row(item)}</li>
      {/each}
    </ul>
  </details>
{/if}

<style>
  .well {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 0;
    color: var(--muted);
  }
  .card {
    padding: 8px 20px;
  }
  details {
    margin-top: -10px;
    font-size: 13.5px;
    color: var(--muted);
  }
  summary {
    width: fit-content;
    padding: 2px 4px;
    cursor: pointer;
    border-radius: 6px;
  }
  details ul {
    margin-top: 4px;
    padding: 0 10px;
  }
  .said {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    column-gap: 10px;
  }
  strong {
    font-weight: 620;
  }
  .text {
    color: var(--muted);
  }
</style>
