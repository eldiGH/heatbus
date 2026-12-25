<!-- For how long valves are opened or closed by hand (`lib/valvetest.ts`): 10 minutes, an hour, or a length typed. -->
<script lang="ts">
  import { LENGTHS, MOST_MIN, minutesOf } from '../lib/valvetest.ts';
  import { fold } from './moves.ts';

  let {
    minutes = $bindable(),
  }: {
    /** The length; `null` while what is typed is none. */
    minutes: number | null;
  } = $props();

  /** Whether another length than those offered is typed. */
  let own = $state(false);
  let text = $state('');
</script>

<div class="length" role="group" aria-label="For how long">
  <span class="sub">For</span>
  {#each LENGTHS as offered (offered)}
    <button
      type="button"
      class={{ button: true, on: !own && minutes === offered }}
      aria-pressed={!own && minutes === offered}
      onclick={() => {
        own = false;
        minutes = offered;
      }}
    >
      {offered < 60 ? `${offered} min` : `${offered / 60} h`}
    </button>
  {/each}
  <button
    type="button"
    class={{ button: true, on: own }}
    aria-pressed={own}
    onclick={() => {
      own = true;
      minutes = minutesOf(text);
    }}
  >
    Other
  </button>
  {#if own}
    <span class="own">
      <input
        class="input"
        type="text"
        inputmode="numeric"
        autocomplete="off"
        placeholder="120"
        aria-label="Minutes, up to {MOST_MIN}"
        aria-invalid={text !== '' && minutes === null}
        bind:value={text}
        oninput={() => {
          minutes = minutesOf(text);
        }}
      />
      <span class="sub">min</span>
    </span>
  {/if}
</div>
{#if own && text !== '' && minutes === null}
  <p class="wrong" role="alert" transition:fold>Whole minutes, 1 to {MOST_MIN} (8 h).</p>
{/if}

<style>
  .length {
    margin: 8px 0;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
  }
  .on {
    color: var(--warm);
    border-color: var(--warm);
  }
  .own {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .input {
    width: 72px;
  }
  .wrong {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--wait);
  }
</style>
