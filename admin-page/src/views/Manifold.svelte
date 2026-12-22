<!-- A coordinator's manifold (`lib/manifold.ts`): its actuator channels, each with its room, whether its loop is open
     and why, and its actuators (`lib/channels.ts`), how long each room's loops are, and the least length kept open. All
     of it is set here, after "Edit": a draft until saved (`lib/draft.ts`), and what it takes from a room is said first. -->
<script lang="ts">
  import { channelWords, openWords } from '../lib/channels.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import {
    TYPES,
    channelsOf,
    chooseRoom,
    chooseType,
    lengthError,
    lengthsWrong,
    loopsField,
    manifoldLosses,
    roomChoices,
    roomField,
    roomName,
    roomsOn,
    typeField,
    typeLoops,
  } from '../lib/manifold.ts';
  import type { Channel } from '../lib/messages.ts';
  import { href } from '../lib/route.ts';
  import type { House } from '../lib/tree.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import { appear, fold } from './moves.ts';

  let {
    path,
    channels,
    house,
    stale,
    live,
    drafts,
  }: {
    /** The coordinator's path. */
    path: string;
    channels: readonly Channel[];
    house: House;
    /** Whether the coordinator is silent: its channels are then as it last told them. */
    stale: boolean;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const draft = drafts.manifold(path);

  let opened = $state(false);
  let form = $derived($draft.shown);
  /** One left unsaved is open when the page is opened again. */
  let editing = $derived(form !== null && (opened || $draft.changed || $draft.saving));
  let locked = $derived(!live || house.confirming !== null || $draft.saving);

  let rows = $derived(
    channels.map((channel, number) => {
      const zone = channel.zone === null ? undefined : house.zones.get(channel.zone);
      const name = channel.zone === null ? null : roomName(house, channel.zone);
      return { number, zone, name, words: channelWords(channel, zone) };
    }),
  );
  let summary = $derived(openWords(channels));
  let wiring = $derived(
    form
      ? channelsOf(form).map((channel) => ({
          channel,
          room: form[roomField(channel)] ?? null,
          type: form[typeField(channel)],
        }))
      : [],
  );
  /** The rooms here with their loops' length; none is told of a room the feed tells nothing of. */
  let loops = $derived(
    form
      ? roomsOn(form).flatMap((room) => {
          const text = form[loopsField(room)];
          return text === undefined ? [] : [{ room, name: roomName(house, room), text }];
        })
      : [],
  );
  /** Whether its firmware has a least length to set. */
  let hasLeast = $derived((house.boards.get(path)?.minOpen ?? null) !== null);
  let lost = $derived(form && $draft.changed ? manifoldLosses(house, path, form) : []);

  async function save() {
    await draft.save();
    if (!$draft.changed) opened = false;
  }
</script>

{#snippet length(
  label: string,
  hint: string | null,
  value: string,
  none: string,
  off: boolean,
  set: (text: string) => void,
)}
  <label class="setting">
    <span>
      {label}
      {#if hint}<span class="hint">{hint}</span>{/if}
    </span>
    <input
      class="input length"
      type="text"
      inputmode="decimal"
      autocomplete="off"
      placeholder={none}
      aria-invalid={lengthError(value) !== null}
      disabled={off}
      {value}
      oninput={(event) => {
        set(event.currentTarget.value);
      }}
    />
  </label>
  {#if lengthError(value)}
    <p class="wrong" transition:fold role="alert">{lengthError(value)}</p>
  {/if}
{/snippet}

<section class="card manifold">
  <div class="card-top">
    <div>
      <div class="label">Manifold</div>
      {#if summary}<span class="sub figures">{summary}</span>{/if}
    </div>
    <div class="right">
      <Said sign={$draft.said} />
      {#if form && channels.length > 0 && !$draft.changed}
        <button
          type="button"
          class="button"
          disabled={!editing && !live}
          onclick={() => {
            opened = !opened;
          }}
        >
          {editing ? 'Done' : 'Edit'}
        </button>
      {/if}
    </div>
  </div>
  {#if stale}
    <p class="sub" transition:fold>As it last told them: it does not answer.</p>
  {/if}

  {#if form && editing}
    <div class="part" in:appear>
      <ul class="rows">
        {#each wiring as { channel, room, type } (channel)}
          <li class="wiring">
            <span class="number figures" aria-hidden="true">{channel + 1}</span>
            <select
              class="input"
              aria-label="Room on channel {channel + 1}"
              disabled={locked}
              value={room === null ? '' : String(room)}
              onchange={(event) => {
                const { value } = event.currentTarget;
                draft.edit(chooseRoom(house, form, channel, value === '' ? null : Number(value)));
              }}
            >
              {#each roomChoices(house, path, room) as [value, words] (value)}<option {value}>{words}</option>{/each}
            </select>
            {#if room !== null}
              <select
                class="input type"
                aria-label="Actuators on channel {channel + 1}"
                disabled={locked}
                value={type}
                onchange={(event) => {
                  const chosen = TYPES.find(([value]) => value === event.currentTarget.value);
                  if (chosen) draft.edit(chooseType(channel, chosen[0]));
                }}
              >
                {#each TYPES as [value, words] (value)}
                  <option {value}>{words}{value === house.actuators ? ', as the house' : ''}</option>
                {/each}
              </select>
            {/if}
          </li>
        {/each}
      </ul>

      {#if loops.length > 0}
        <div class="lengths" transition:fold>
          <div class="label">Length of the loops, m</div>
          <p class="hint">All of a room’s loops together.</p>
          {#each loops as { room, name, text } (room)}
            {@render length(name, null, text, 'Not known', locked, (typed) => {
              draft.edit(typeLoops(room, typed));
            })}
          {/each}
        </div>
      {/if}
      {#if hasLeast}
        <div class="lengths">
          {@render length(
            'Always keep open, m',
            stale
              ? 'The coordinator keeps this itself: it can be set once it answers.'
              : 'Loops kept open however warm the rooms are, for the pump.',
            form.minOpen,
            'None',
            locked || stale,
            (typed) => {
              draft.edit({ minOpen: typed });
            },
          )}
        </div>
      {/if}

      {#each lost as words (words)}
        <p class="wrong" transition:fold>{words}</p>
      {/each}
      {#if $draft.changed}
        <DraftBar
          what="The manifold was"
          overtaken={$draft.overtaken}
          error={$draft.error}
          saving={$draft.saving}
          locked={locked || lengthsWrong(form)}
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
        {#each rows as { number, zone, name, words } (number)}
          <li>
            <svelte:element
              this={zone ? 'a' : 'div'}
              class={{ 'row-link': true, plain: !zone, unused: words.flow === 'unused' }}
              href={zone ? href({ view: 'room', zone: zone.zone }) : undefined}
            >
              <span class="number figures" aria-label="Channel {number + 1}">{number + 1}</span>
              <span class="what">
                <span class="name">{name ?? words.valve}</span>
                {#if words.why}<span class="sub">{words.why}</span>{/if}
                {#if name !== null}<span class="sub">{words.feed}</span>{/if}
              </span>
              {#if name !== null}<span class="valve {words.flow}">{words.valve}</span>{/if}
              {#if zone}<span class="chevron" aria-hidden="true">›</span>{/if}
            </svelte:element>
          </li>
        {:else}
          <li><p class="empty">This board has no actuator channels.</p></li>
        {/each}
      </ul>
      {#if form && (loops.length > 0 || hasLeast)}
        <dl class="facts loops">
          {#each loops as { room, name, text } (room)}
            <div>
              <dt>{name}, loops</dt>
              <dd class="figures">{text ? `${text} m` : 'Length not known'}</dd>
            </div>
          {/each}
          {#if hasLeast}
            <div>
              <dt>Always kept open</dt>
              <dd class="figures">{form.minOpen === '' ? 'No least length' : `${form.minOpen} m`}</dd>
            </div>
          {/if}
        </dl>
      {/if}
    </div>
  {/if}
</section>

<style>
  .manifold {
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
    margin-top: 6px;
  }
  .loops {
    border-top: 1px solid var(--line);
  }
  .wiring {
    padding: 9px 0;
    display: grid;
    grid-template-columns: 26px minmax(0, 1fr) minmax(0, 1fr);
    align-items: center;
    gap: 8px 12px;
  }
  .wiring .input {
    width: 100%;
    min-width: 0;
  }
  .lengths {
    max-width: 640px;
    padding-top: 14px;
    border-top: 1px solid var(--line);
  }
  .lengths + .lengths {
    padding-top: 0;
  }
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
  /* On a phone a channel's actuators stand below its room. */
  @media (max-width: 560px) {
    .wiring {
      grid-template-columns: 26px minmax(0, 1fr);
    }
    .wiring .type {
      grid-column: 2;
    }
  }
  .plain:hover {
    background: none;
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
    border-radius: 50%;
  }
  .unused .name {
    font-weight: 400;
    color: var(--faint);
  }
  .valve {
    flex: none;
    font-weight: 600;
    color: var(--muted);
    transition: color var(--slow) var(--ease);
  }
  .valve.open {
    color: var(--warm);
  }
  .valve.kept {
    color: var(--cool);
  }
</style>
