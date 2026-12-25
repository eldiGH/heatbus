<!-- A coordinator's manifold (`lib/manifold.ts`): its actuator channels, each with its room, whether its loop is open
     and why, its actuators (`lib/channels.ts`) and how long its loop is, the least length kept open, and what each room
     has together. All of it is set here, after "Edit", a line a channel: a draft until saved (`lib/draft.ts`), and what
     it takes from a room is said first. "Try valves" gives each channel, and each room with loops here, "Open" and
     "Close", by hand for as long as chosen (`lib/valvetest.ts`). -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import { channelWords, openWords, waitingWords } from '../lib/channels.ts';
  import { type Command, type Outcome, after } from '../lib/control.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import {
    channelsOf,
    chooseRoom,
    chooseType,
    handWords,
    lengthError,
    lengthField,
    lengthsWrong,
    loopsState,
    manifoldLosses,
    reliesOn,
    roomChannels,
    roomChoices,
    roomField,
    roomLoops,
    roomName,
    typeChoices,
    typeField,
    typeLength,
  } from '../lib/manifold.ts';
  import type { Channel } from '../lib/messages.ts';
  import { href } from '../lib/route.ts';
  import { type House, zonesInOrder } from '../lib/tree.ts';
  import { LENGTHS, ValveTest, testOf } from '../lib/valvetest.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import Tries from './Tries.svelte';
  import TryLength from './TryLength.svelte';
  import { appear, fold } from './moves.ts';

  let {
    path,
    channels,
    house,
    stale,
    rootTime,
    live,
    ask,
    drafts,
  }: {
    /** The coordinator's path. */
    path: string;
    channels: readonly Channel[];
    house: House;
    /** Whether the coordinator is silent: its channels are then as it last told them. */
    stale: boolean;
    /** The root's clock now, ms since the Unix epoch; `null` while it is not set. */
    rootTime: number | null;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const draft = drafts.manifold(path);

  // svelte-ignore state_referenced_locally
  const valves = new ValveTest(path, { ask: (command) => ask(command), after });
  $effect(() => {
    valves.feed(channels);
  });
  onDestroy(() => {
    valves.drop();
  });
  /** Whether the rows have "Open" and "Close". */
  let trying = $state(false);
  let tested = $derived(testOf(channels));
  let minutes = $state<number | null>(LENGTHS[0]);

  let opened = $state(false);
  let form = $derived($draft.shown);
  /** One left unsaved is open when the page is opened again. */
  let editing = $derived(form !== null && (opened || $draft.changed || $draft.saving));
  let locked = $derived(!live || house.confirming !== null || $draft.saving);

  let rows = $derived(
    channels.map((channel, number) => {
      const zone = channel.zone === null ? undefined : house.zones.get(channel.zone);
      const name = channel.zone === null ? null : roomName(house, channel.zone);
      const length = zone?.lengths.get(number);
      const relies = zone ? reliesOn(house, zone, path) : null;
      return { number, zone, name, words: channelWords(channel, zone, stale ? null : rootTime), length, relies };
    }),
  );
  /** The rooms with loops here, to try whole. */
  let served = $derived(
    zonesInOrder(house.zones)
      .filter((zone) => zone.board === path && zone.channels !== 0)
      .map((zone) => ({
        zone: zone.zone,
        name: roomName(house, zone.zone),
        loops: roomChannels(zone.channels),
        flow: handWords(house, zone) ?? loopsState(house, zone)?.words ?? null,
      })),
  );
  let summary = $derived(openWords(channels));
  let waiting = $derived(waitingWords(channels));
  let wiring = $derived(
    form
      ? channelsOf(form).map((channel) => ({
          channel,
          room: form[roomField(channel)] ?? null,
          type: form[typeField(channel)],
          text: form[lengthField(channel)] ?? '',
        }))
      : [],
  );
  let types = $derived(typeChoices(house.actuators));
  /** What each room has here together, as the form is filled in. */
  let loops = $derived(form ? roomLoops(form) : []);
  /** Whether its firmware has a least length to set. */
  let hasLeast = $derived((house.boards.get(path)?.minOpen ?? null) !== null);
  let lost = $derived(form && $draft.changed ? manifoldLosses(house, path, form) : []);

  async function save() {
    await draft.save();
    if (!$draft.changed) opened = false;
  }
</script>

{#snippet metres(label: string, value: string, none: string, off: boolean, set: (text: string) => void)}
  <span class="metres">
    <input
      class="input"
      type="text"
      inputmode="decimal"
      autocomplete="off"
      placeholder={none}
      aria-label={label}
      aria-invalid={lengthError(value) !== null}
      disabled={off}
      {value}
      oninput={(event) => {
        set(event.currentTarget.value);
      }}
    />
    <span class="sub" aria-hidden="true">m</span>
  </span>
{/snippet}

{#snippet totals()}
  {#each loops as { room, channels: on, length } (room)}
    <div>
      <dt>{roomName(house, room)}<span class="hint">{on}</span></dt>
      <dd class="figures">{length}</dd>
    </div>
  {/each}
{/snippet}

<section class="card manifold">
  <div class="card-top">
    <div>
      <div class="label">Manifold</div>
      {#if summary}<span class="sub figures">{summary}</span>{/if}
      {#if waiting}<div class="sub figures" transition:fold>{waiting}</div>{/if}
    </div>
    <div class="right">
      <Said sign={$draft.said} />
      {#if channels.length > 0 && !editing}
        <button
          type="button"
          class="button"
          disabled={!trying && (!live || stale)}
          onclick={() => {
            trying = !trying;
          }}
        >
          {trying ? 'Done' : 'Try valves'}
        </button>
      {/if}
      {#if form && channels.length > 0 && !$draft.changed && !trying}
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
      <p class="hint">
        “Default” actuators are of the type set in <a href={href({ view: 'settings' })}>Settings → Actuators</a>.
      </p>
      <div class="wiring heads sub" aria-hidden="true">
        <span></span><span>Room</span><span>Actuators</span><span>Loop’s length</span>
      </div>
      <ul class="rows">
        {#each wiring as { channel, room, type, text } (channel)}
          <li class="wiring">
            <span class="number figures" aria-hidden="true">{channel + 1}</span>
            <select
              class="input"
              aria-label="Room on channel {channel + 1}"
              disabled={locked}
              value={room === null ? '' : String(room)}
              onchange={(event) => {
                const { value } = event.currentTarget;
                draft.edit(chooseRoom(channel, value === '' ? null : Number(value)));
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
                  const chosen = types.find(([value]) => value === event.currentTarget.value);
                  if (chosen) draft.edit(chooseType(channel, chosen[0]));
                }}
              >
                {#each types as [value, words] (value)}<option {value}>{words}</option>{/each}
              </select>
              <!-- None for a room the feed tells nothing of: nothing would show that it was taken. -->
              {#if house.zones.has(room)}
                {@render metres(
                  `Length of the loop on channel ${channel + 1}, m`,
                  text,
                  'Not known',
                  locked,
                  (typed) => {
                    draft.edit(typeLength(channel, typed));
                  },
                )}
                {#if lengthError(text)}
                  <p class="wrong" transition:fold role="alert">{lengthError(text)}</p>
                {/if}
              {/if}
            {/if}
          </li>
        {/each}
      </ul>

      {#if hasLeast}
        <div class="least">
          <div class="setting">
            <span>
              Always keep open
              <span class="hint">
                {stale
                  ? 'The coordinator keeps this itself: it can be set once it answers.'
                  : 'Loops kept open however warm the rooms are, for the pump.'}
              </span>
            </span>
            {@render metres('Always keep open, m', form.minOpen, 'None', locked || stale, (typed) => {
              draft.edit({ minOpen: typed });
            })}
          </div>
          {#if lengthError(form.minOpen)}
            <p class="wrong" transition:fold role="alert">{lengthError(form.minOpen)}</p>
          {/if}
        </div>
      {/if}
      {#if loops.length > 0}
        <div class="together">
          <div class="label">Loops by room</div>
          <dl class="facts">{@render totals()}</dl>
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
      {#if trying}
        <div transition:fold>
          <p class="hint">
            Opens or closes a valve, or all of a room’s, to see at the manifold which they are. A valve takes some
            minutes to move. They go back to what their rooms need by themselves, or as you try another.
          </p>
          <TryLength bind:minutes />
        </div>
      {/if}
      {#if $valves.error}<p class="wrong" role="alert" transition:fold>{$valves.error}</p>{/if}
      <ul class="rows">
        {#each rows as { number, zone, name, words, length, relies } (number)}
          <li class={{ tried: trying }}>
            <svelte:element
              this={zone && !trying ? 'a' : 'div'}
              class={{ 'row-link': true, plain: !zone || trying, unused: name === null }}
              href={zone && !trying ? href({ view: 'room', zone: zone.zone }) : undefined}
            >
              <span class="number figures" aria-label="Channel {number + 1}">{number + 1}</span>
              <span class="what">
                <span class="name">{name ?? 'Not in use'}</span>
                {#if words.flow !== 'unused'}
                  <!-- Not at the row's end: "Open" beside the chevron reads as a button (owner, 22.12.2026). -->
                  <span class="sub figures">
                    <span class="valve {words.flow}">{words.valve}</span>{words.why ? ` · ${words.why}` : ''}
                  </span>
                  <span class="sub figures">
                    {words.type}{length === undefined ? '' : `, ${length} m of loop`} · {words.power}
                  </span>
                {/if}
                {#if relies}<span class="sub">{relies}: open while the line to it is down</span>{/if}
              </span>
              {#if zone && !trying}<span class="chevron" aria-hidden="true">›</span>{/if}
            </svelte:element>
            {#if trying}
              <Tries
                label="Channel {number + 1}"
                target={{ channel: number }}
                {valves}
                shown={tested}
                {minutes}
                locked={!live || stale}
              />
            {/if}
          </li>
        {:else}
          <li><p class="empty">This board has no actuator channels.</p></li>
        {/each}
      </ul>
      {#if trying && served.length > 0}
        <div class="together" transition:fold>
          <div class="label">Whole rooms</div>
          <ul class="rows">
            {#each served as { zone, name, loops: on, flow } (zone)}
              <li class="tried">
                <span class="whole">
                  <span class="name">{name}</span>
                  <span class="sub">{on}{flow ? ` · ${flow}` : ''}</span>
                </span>
                <Tries label={name} target={{ zone }} {valves} shown={tested} {minutes} locked={!live || stale} />
              </li>
            {/each}
          </ul>
        </div>
      {/if}
      {#if form && (loops.length > 0 || hasLeast)}
        <div class="together">
          <dl class="facts">
            {#if hasLeast}
              <div>
                <dt>Always kept open</dt>
                <dd class="figures">{form.minOpen === '' ? 'No least length' : `${form.minOpen} m`}</dd>
              </div>
            {/if}
          </dl>
          {#if loops.length > 0}
            <div class="label">Loops by room</div>
            <dl class="facts">{@render totals()}</dl>
          {/if}
        </div>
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
  .together,
  .least {
    padding-top: 14px;
    border-top: 1px solid var(--line);
  }
  .together .facts {
    max-width: 640px;
  }
  .facts + .label {
    margin-top: 18px;
  }
  .wiring {
    padding: 9px 0;
    display: grid;
    grid-template-columns: 26px minmax(0, 1fr) minmax(0, 1fr) 126px;
    align-items: center;
    gap: 8px 12px;
  }
  .wiring .input {
    width: 100%;
    min-width: 0;
  }
  .wiring .wrong {
    grid-column: 2 / -1;
    margin: 0;
  }
  .heads {
    padding-bottom: 0;
  }
  .hint {
    display: block;
  }
  .metres {
    width: 126px;
    flex: none;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .metres .input {
    width: 100%;
    min-width: 0;
  }
  .wrong {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--wait);
  }
  /* On a phone a channel's actuators and its loop's length stand below its room. */
  @media (max-width: 560px) {
    .wiring {
      grid-template-columns: 26px minmax(0, 1fr);
    }
    .wiring .type,
    .wiring .metres {
      grid-column: 2;
    }
    .heads {
      display: none;
    }
    .tried {
      padding-bottom: 10px;
    }
  }
  .tried {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 4px 12px;
  }
  .tried > .row-link {
    flex: 1 1 260px;
    min-width: 0;
  }
  .whole {
    flex: 1 1 200px;
    min-width: 0;
    padding: 10px 0;
    display: flex;
    flex-direction: column;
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
