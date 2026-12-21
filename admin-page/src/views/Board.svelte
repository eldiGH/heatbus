<!-- A coordinator's own settings, on its page (`lib/board.ts`): what each of its ports does, and the least length of
     loops its manifold keeps open. A draft until saved (`lib/draft.ts`), and saved once the board itself shows it;
     what a port set to something else cuts off is said first. -->
<script lang="ts">
  import { fade, slide } from 'svelte/transition';

  import {
    type BoardForm,
    Holds,
    boardForm,
    boardSettings,
    boardTaken,
    cutOff,
    field,
    isUplink,
    modeChoices,
    modeOf,
    onPort,
  } from '../lib/board.ts';
  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { Draft } from '../lib/draft.ts';
  import type { Board } from '../lib/messages.ts';
  import { loopsError } from '../lib/place.ts';
  import type { House } from '../lib/tree.ts';
  import DraftBar from './DraftBar.svelte';

  let {
    board,
    house,
    stale,
    live,
    ask,
  }: {
    board: Board;
    house: House;
    /** Whether the coordinator is silent: nothing can be set on it then. */
    stale: boolean;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const holds = new Holds({ after });
  const draft = new Draft<BoardForm>({
    after,
    taken: boardTaken,
    write: async (change) => holds.seen(change, await ask(boardSettings(board.path, change))),
  });
  $effect(() => {
    const form = boardForm(board);
    holds.feed(form);
    draft.feed(form);
  });

  let form = $derived($draft.shown);
  let locked = $derived(!live || stale || $draft.saving);
  let noLength = $derived(form && loopsError(form.minOpen));
  let ports = $derived(
    board.ports.map((told, i) => ({
      port: i + 1,
      mode: form?.[field(i + 1)] ?? told,
      uplink: isUplink(board, i + 1),
      answers: onPort(house, board.path, i + 1)?.stale === false,
    })),
  );
  let lost = $derived(form && $draft.changed ? cutOff(house, board, form) : []);
</script>

{#if form}
  <section class="card">
    <div class="card-top">
      <div>
        <div class="label">Ports and manifold</div>
        {#if stale}<p class="hint">As it last told them: they can be set once it answers.</p>{/if}
      </div>
      {#if $draft.justSaved}
        <span class="saved" role="status" transition:fade={{ duration: 200 }}>Saved</span>
      {/if}
    </div>

    {#each ports as { port, mode, uplink, answers } (port)}
      <label class="setting">
        <span>
          Port {port}
          {#if uplink}<span class="hint">The line it is reached by.</span>{/if}
        </span>
        <select
          class="input"
          disabled={locked || uplink}
          value={mode ?? ''}
          onchange={(event) => {
            const chosen = modeOf(event.currentTarget.value);
            if (chosen) draft.edit({ [field(port)]: chosen });
          }}
        >
          {#each modeChoices(board, port, mode, answers) as [value, words] (value)}<option {value}>
              {words}
            </option>{/each}
        </select>
      </label>
    {/each}

    <label class="setting">
      <span>
        Least open length, m
        <span class="hint">Loops kept open however warm the rooms are, for the pump.</span>
      </span>
      <input
        class="input length"
        type="text"
        inputmode="decimal"
        autocomplete="off"
        placeholder="None"
        aria-invalid={noLength !== null}
        disabled={locked}
        value={form.minOpen}
        oninput={(event) => {
          draft.edit({ minOpen: event.currentTarget.value });
        }}
      />
    </label>
    {#if noLength}
      <p class="wrong" role="alert">{noLength}</p>
    {/if}

    {#each lost as words (words)}
      <p class="wrong" transition:slide={{ duration: 200 }}>{words}</p>
    {/each}
    {#if $draft.changed}
      <DraftBar
        what="A port or the length was"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        locked={locked || noLength !== null}
        ondiscard={() => {
          draft.discard();
        }}
        onsave={() => draft.save()}
      />
    {/if}
  </section>
{/if}

<style>
  .setting .hint {
    display: block;
  }
  .setting > .length {
    width: 110px;
    flex: none;
  }
  .wrong {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--wait);
  }
</style>
