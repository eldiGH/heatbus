<!-- Which way the house's actuators work, in the settings (§6.2): every channel's but those with a type of
     their own (`Manifold.svelte`). A draft until saved (`lib/draft.ts`), as a wrong type turns the heating round:
     every channel it would change is listed first (owner, 22.12.2026). -->
<script lang="ts">
  import type { Drafts } from '../lib/drafts.ts';
  import { TYPES, followers } from '../lib/manifold.ts';
  import { href } from '../lib/route.ts';
  import type { House } from '../lib/tree.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import { fold } from './moves.ts';

  let {
    house,
    live,
    drafts,
  }: {
    house: House;
    /** Whether the feed is open: nothing can be saved while it is not. */
    live: boolean;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const draft = drafts.actuators();

  let form = $derived($draft.shown);
  let locked = $derived(!live || $draft.saving);
  let turned = $derived($draft.changed ? followers(house) : []);
  let count = $derived(turned.reduce((sum, { count: channels }) => sum + channels, 0));
</script>

{#if form}
  <section class="card">
    <div class="card-top">
      <div>
        <div class="label">Actuators</div>
        <p class="hint">
          What the valves do without power. Used by every channel set to “Default” on its coordinator’s page; one with a
          type of its own keeps it.
        </p>
      </div>
      <Said sign={$draft.said} />
    </div>

    <label class="setting">
      <span>Default type</span>
      <select
        class="input"
        disabled={locked}
        value={form.actuator_type}
        onchange={(event) => {
          const chosen = TYPES.find(([value]) => value === event.currentTarget.value);
          if (chosen) draft.edit({ actuator_type: chosen[0] });
        }}
      >
        {#each TYPES as [value, words] (value)}<option {value}>{words}</option>{/each}
      </select>
    </label>

    {#if count > 0}
      <div class="turned" role="status" transition:fold>
        <strong>This changes {count === 1 ? '1 channel' : `${count} channels`}</strong>
        <p>
          {count === 1 ? 'It is' : 'They are'} set to “Default”. Where the actuator fitted is not of the new type, its valve
          will open when it should close. To keep a channel as it is, give it a type of its own first.
        </p>
        <ul>
          {#each turned as { board, name, rooms } (board)}
            <li>
              <a href={href({ view: 'device', path: board })}>{name}</a>
              <ul>
                {#each rooms as room (room)}<li>{room}</li>{/each}
              </ul>
            </li>
          {/each}
        </ul>
      </div>
    {:else if $draft.changed}
      <p class="hint" role="status" transition:fold>No channel is set to “Default”, so this changes none now.</p>
    {/if}
    {#if $draft.changed}
      <DraftBar
        what="The default type was"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        {locked}
        save={count === 0 ? 'Save' : count === 1 ? 'Change 1 channel' : `Change ${count} channels`}
        ondiscard={() => {
          draft.discard();
        }}
        onsave={() => draft.save()}
      />
    {/if}
  </section>
{/if}

<style>
  .card {
    max-width: 640px;
  }
  .turned {
    margin-top: 12px;
    padding: 12px 14px;
    font-size: 13.5px;
    background: color-mix(in srgb, var(--wait) 10%, transparent);
    border-radius: 8px;
  }
  .turned strong {
    color: var(--wait);
  }
  .turned p {
    margin: 4px 0 10px;
  }
  .turned ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .turned li + li {
    margin-top: 8px;
  }
  .turned ul ul li {
    margin: 2px 0 0;
    color: var(--muted);
  }
  .turned a {
    font-weight: 600;
    text-decoration: underline;
  }
</style>
