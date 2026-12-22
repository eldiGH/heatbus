<!-- A coordinator's ports (`lib/board.ts`): what is on each, and, after "Change", what each is set to. That is a draft
     until saved (`lib/draft.ts`), and saved once the board itself shows it; what a port set to something else cuts off
     is said first. -->
<script lang="ts">
  import { HEALTH_WORDS, health } from '../lib/attention.ts';
  import { cutOff, field, isUplink, modeChoices, modeOf, portsOf } from '../lib/board.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import { degrees } from '../lib/format.ts';
  import { href, itemOf } from '../lib/route.ts';
  import type { House } from '../lib/tree.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import { appear, fold } from './moves.ts';

  let {
    path,
    house,
    stale,
    live,
    drafts,
  }: {
    /** The coordinator's path. */
    path: string;
    house: House;
    /** Whether the coordinator is silent: nothing can be set on it then. */
    stale: boolean;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const draft = drafts.board(path);

  let opened = $state(false);
  /** What its ports can be set to; none from a coordinator whose firmware does not tell. */
  let board = $derived(house.boards.get(path));
  let form = $derived($draft.shown);
  let editing = $derived(form !== null && (opened || $draft.changed || $draft.saving));
  let locked = $derived(!live || stale || $draft.saving);
  let ports = $derived(
    portsOf(house, path).map((row) => ({
      ...row,
      /** What its device's page shares with its row. */
      item: row.device && itemOf({ view: 'device', path: row.device.path }),
      mode: form?.[field(row.port)] ?? null,
    })),
  );
  let lost = $derived(board && form && $draft.changed ? cutOff(house, board, form) : []);

  async function save() {
    await draft.save();
    if (!$draft.changed) opened = false;
  }
</script>

<section class="card ports">
  <div class="card-top">
    <div class="label">Ports</div>
    <div class="right">
      <Said sign={$draft.said} />
      {#if board && board.minOpen !== null && form && !$draft.changed}
        <button
          type="button"
          class="button"
          disabled={!editing && locked}
          onclick={() => {
            opened = !opened;
          }}
        >
          {editing ? 'Done' : 'Change'}
        </button>
      {/if}
    </div>
  </div>

  {#if board && form && editing}
    <div class="part" in:appear>
      <p class="hint">
        {#if stale}
          As it last told them: they can be set once it answers.
        {:else if path === 'root'}
          What is connected to each port. The root does not find it out by itself.
        {:else}
          What is connected to each port. One not set finds its device by itself.
        {/if}
      </p>
      {#each ports as { port, device, mode } (port)}
        <label class="setting">
          <span>
            Port {port}
            {#if isUplink(board, port)}<span class="hint">The line it is reached by.</span>{/if}
          </span>
          <select
            class="input"
            disabled={locked || isUplink(board, port)}
            value={mode ?? ''}
            onchange={(event) => {
              const chosen = modeOf(event.currentTarget.value);
              if (chosen) draft.edit({ [field(port)]: chosen });
            }}
          >
            {#each modeChoices(board, port, mode, device?.stale === false) as [value, words] (value)}
              <option {value}>{words}</option>
            {/each}
          </select>
        </label>
      {/each}
      {#each lost as words (words)}
        <p class="wrong" transition:fold>{words}</p>
      {/each}
      {#if $draft.changed}
        <DraftBar
          what="A port was"
          overtaken={$draft.overtaken}
          error={$draft.error}
          saving={$draft.saving}
          {locked}
          ondiscard={() => {
            draft.discard();
            opened = false;
          }}
          onsave={save}
        />
      {/if}
    </div>
  {:else}
    <div class="part" in:appear>
      <ul class="rows">
        {#each ports as { port, device, item, name, sub } (port)}
          <li>
            <svelte:element
              this={device ? 'a' : 'div'}
              class={{ 'row-link': true, plain: !device }}
              href={device ? href({ view: 'device', path: device.path }) : undefined}
              data-shared={item ? `${item}/card` : undefined}
            >
              <span class="number figures" aria-label="Port {port}">{port}</span>
              <span class="what">
                <span class="name" data-shared={item ? `${item}/name` : undefined}>{name}</span>
                {#if sub}<span class="sub">{sub}</span>{/if}
              </span>
              {#if device?.readings}
                <span class="reading figures">{degrees(device.readings.temperature)}</span>
              {/if}
              {#if device}
                <span class="dot {health(device)}" role="img" aria-label={HEALTH_WORDS[health(device)]}></span>
                <span class="chevron" aria-hidden="true">›</span>
              {/if}
            </svelte:element>
          </li>
        {:else}
          <li><p class="empty">Nothing found.</p></li>
        {/each}
      </ul>
    </div>
  {/if}
</section>

<style>
  .ports {
    grid-column: 1 / -1;
  }
  .right {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
  }
  .rows {
    margin: 6px 0 -10px;
  }
  .plain:hover {
    background: none;
  }
  .plain .name {
    font-weight: 400;
    color: var(--muted);
  }
  .number {
    flex: none;
    width: 26px;
    height: 26px;
    display: grid;
    place-items: center;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--muted);
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 8px;
  }
  .reading {
    font-weight: 600;
  }
  .setting {
    max-width: 640px;
  }
  .setting .hint {
    display: block;
  }
  .wrong {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--wait);
  }
</style>
