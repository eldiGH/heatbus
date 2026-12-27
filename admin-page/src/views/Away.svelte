<!-- Away (§8.7, `lib/absence.ts`) on the rooms' overview: one temperature in every room until a time. While it runs,
     what it is and which rooms differ, with its change and its end; else a button that opens its form. The temperature
     offered is the last one it had, which the root remembers. -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import { AWAY_MAX, AWAY_MIN, awayCommand, awayPlan, awayWords } from '../lib/absence.ts';
  import { Act, type Command, type Outcome, after } from '../lib/control.ts';
  import { fieldsOf, until, untilWords } from '../lib/hold.ts';
  import type { Away } from '../lib/messages.ts';
  import type { House } from '../lib/tree.ts';
  import Stepper from './Stepper.svelte';
  import { fold } from './moves.ts';

  let {
    away,
    house,
    now,
    live,
    ask,
  }: {
    /** As the root tells it. */
    away: Away;
    house: House;
    /** The time by the root's clock where it is known, else by this browser's. */
    now: number;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  let said = $derived(awayWords(away, house, now));

  let choosing = $state(false);
  let value = $state(AWAY_MIN);
  let hour = $state('');
  /** Empty for the next time the clock shows the hour. */
  let day = $state('');
  let end = $derived(until(hour, day, now));
  let plan = $derived(awayPlan(house, value, end));

  /** Open the form at what runs, or at the last temperature with its end to choose. */
  function open() {
    value = away.value;
    ({ hour, day } = away.until === null ? { hour: '', day: '' } : fieldsOf(away.until));
    choosing = true;
  }

  /** It being set or ended, until the feed shows it. */
  const doing = new Act<'set' | 'end'>(after);
  /** The last message about it, which what is being done is looked for in. */
  // svelte-ignore state_referenced_locally
  let last = away;
  $effect(() => {
    last = away;
    doing.told();
  });
  onDestroy(() => {
    doing.drop();
  });

  async function set() {
    const command = awayCommand(value, end);
    if (command === null) return;
    const [asked, before] = [value, last];
    const taken = await doing.do(
      'set',
      () => ask(command),
      () => (last.until === null || last.value !== asked ? 'no' : last === before ? 'maybe' : 'yes'),
    );
    if (taken) choosing = false;
  }

  async function finish() {
    choosing = false;
    await doing.do(
      'end',
      () => ask({ type: 'end_away' }),
      () => (last.until === null ? 'yes' : 'no'),
    );
  }
</script>

<section class={{ card: said.title !== null || choosing, away: true }}>
  <div class="top">
    {#if said.title !== null}
      <strong class="figures" role="status">{said.title}</strong>
    {:else if choosing}
      <strong>Away</strong>
    {/if}
    <span class="buttons">
      {#if !choosing}
        <button type="button" class="button" disabled={!live || $doing.busy !== null} onclick={open}>
          {said.title === null ? 'Away…' : 'Change…'}
        </button>
      {/if}
      {#if said.title !== null}
        <button type="button" class="button" disabled={!live || $doing.busy !== null} onclick={finish}>
          {#if $doing.busy === 'end'}<span class="spinner" aria-hidden="true"></span>{/if}
          End now
        </button>
      {/if}
    </span>
  </div>

  {#if choosing}
    <form
      transition:fold
      onsubmit={(event) => {
        event.preventDefault();
        void set();
      }}
    >
      <p class="hint">
        Every room with a room unit is held at this temperature, in place of any hold it has, and then goes back to its
        week.
      </p>
      <Stepper
        label="Temperature while away"
        {value}
        min={AWAY_MIN}
        max={AWAY_MAX}
        disabled={!live}
        typing
        onchange={(next: number) => {
          value = next;
        }}
      />
      <div class="until">
        <label>
          <span class="label">Until</span>
          <input class="input figures" type="time" required bind:value={hour} />
        </label>
        <label>
          <span class="label">on</span>
          <input class="input figures" type="date" aria-label="Day, where it is not the next" bind:value={day} />
        </label>
      </div>
      <p class={{ hint: true, far: end !== null && end.kind !== 'ok' }} role="status">{untilWords(end, now)}</p>
      {#each plan as line (line)}
        <p class="hint" transition:fold>{line}</p>
      {/each}
      <span class="buttons">
        <button type="submit" class="button primary" disabled={!live || $doing.busy !== null || end?.kind !== 'ok'}>
          {#if $doing.busy === 'set'}<span class="spinner" aria-hidden="true"></span>{/if}
          {said.title === null ? 'Set away' : 'Change'}
        </button>
        <button
          type="button"
          class="button"
          onclick={() => {
            choosing = false;
          }}
        >
          Cancel
        </button>
      </span>
    </form>
  {:else}
    {#each said.rooms as line (line)}
      <p class="hint" transition:fold>{line}</p>
    {/each}
  {/if}
  {#if $doing.error}
    <p class="failed" transition:fold role="alert">{$doing.error}</p>
  {/if}
</section>

<style>
  .away {
    margin-bottom: 20px;
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 10px 14px;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  form {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 12px;
    padding-top: 12px;
  }
  .hint {
    margin: 0;
  }
  .top + .hint {
    margin-top: 8px;
  }
  .until {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 12px;
  }
  .until label {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .far {
    color: var(--wait);
  }
  .failed {
    margin: 10px 0 0;
  }
</style>
