<!-- The root's network, in the settings: the Wi-Fi it is on, another one tried (`lib/network.ts`, `WifiTrial`), and the
     time server. -->
<script lang="ts">
  import { onDestroy, tick } from 'svelte';

  import { type Command, type Outcome, after } from '../lib/control.ts';
  import { Draft } from '../lib/draft.ts';
  import type { Network } from '../lib/messages.ts';
  import {
    type WifiTrial,
    ntpCommand,
    ntpError,
    ntpWords,
    oldWords,
    ssidError,
    stateWords,
    triedWords,
    wifiPasswordError,
  } from '../lib/network.ts';
  import { type Nearby as Found, Search } from '../lib/nearby.ts';
  import { countdown } from '../lib/time.ts';
  import DraftBar from './DraftBar.svelte';
  import Nearby from './Nearby.svelte';
  import { appear, fold } from './moves.ts';

  let {
    network,
    trial,
    now,
    live,
    ask,
  }: {
    /** As the root tells it; `null` before it did. */
    network: Network | null;
    /** The page's one trial of another Wi-Fi, kept above the views. */
    trial: WifiTrial;
    now: number;
    /** Whether the feed is open: nothing can be set while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  let changing = $state(false);
  let ssid = $state('');
  let password = $state('');
  let open = $state(false);
  /** Whether the password is shown as it is typed. */
  let shown = $state(false);
  let secret: HTMLInputElement | undefined = $state();

  // Said once there is something to say it of.
  let wrongName = $derived(ssid ? ssidError(ssid) : null);
  let wrongPassword = $derived(password && !open ? wifiPasswordError(password) : null);
  let ready = $derived(ssidError(ssid) === null && (open || wifiPasswordError(password) === null));
  // The page as opened here: under a name it may be found on the next network too.
  const address = location.host;

  // svelte-ignore state_referenced_locally
  const wifi = trial;
  let trying = $derived($wifi.trying);
  let left = $derived(trying ? Math.max(0, Math.ceil((trying.until - now) / 1000)) : 0);

  const draft = new Draft<{ ntp: string }>({
    after,
    taken: ({ ntp }) => ({ ntp: ntp.trim() }),
    write: ({ ntp }) => ask(ntpCommand(ntp ?? '')),
  });
  $effect(() => {
    if (network) draft.feed({ ntp: network.ntp ?? '' });
  });
  let ntp = $derived($draft.shown?.ntp ?? '');
  let wrongNtp = $derived(ntpError(ntp));

  const search = new Search({ ask: (command) => ask(command), after });
  onDestroy(() => {
    search.drop();
  });
  $effect(() => {
    if (network) search.feed(network);
  });

  function begin() {
    changing = true;
    void search.start();
  }

  /** `found` is the one to try: its password is what is left to type. */
  async function pick(found: Found) {
    if (found.ssid !== ssid) password = '';
    ({ ssid, open } = found);
    await tick();
    secret?.focus();
  }

  function cancel() {
    search.drop();
    changing = false;
    ssid = '';
    password = '';
    shown = false;
    open = false;
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!ready || !live || $wifi.asking) return;
    shown = false;
    if (await wifi.begin(ssid, open ? '' : password, network?.wifi ?? null)) cancel();
  }
</script>

{#if network}
  <section class="card">
    <div class="card-top">
      <div class="label">Network</div>
      {#if $draft.justSaved}
        <span class="saved" role="status" transition:appear>Saved</span>
      {/if}
    </div>

    <div class="setting">
      <span>Wi-Fi</span>
      <span class="value">{network.wifi ?? 'None'}{network.open ? ' (no password)' : ''}</span>
    </div>
    <div class="setting">
      <span>{stateWords(network.state)}</span>
      <span class="value figures">{network.address ?? ''}</span>
    </div>

    {#if trying}
      <div class="trying" transition:fold role="status">
        <strong>The coordinator is trying “{trying.wifi}”.</strong>
        <p>
          To keep it, open this page over that Wi-Fi and log in if asked. If this device is on another network, join “{trying.wifi}”
          with it first. The page is at <span class="figures">{address}</span>, or at the address the new network gave
          the coordinator.
        </p>
        <p>
          {#if left > 0}
            If nobody does within <span class="figures">{countdown(left)}</span>, or it cannot join, it goes back to
            {oldWords(trying.wifi, trying.from)} by itself.
          {:else}
            It should be back on {oldWords(trying.wifi, trying.from)} by now.
          {/if}
        </p>
      </div>
    {:else if changing}
      <form transition:fold onsubmit={submit}>
        <div class="setting">
          <span role="status">
            {#if $search.error}
              {$search.error}
            {:else if $search.searching || $search.found?.length}
              Networks nearby
            {:else}
              No network was found.
            {/if}
          </span>
          <button
            type="button"
            class="button"
            aria-busy={$search.searching}
            disabled={!live || $search.searching || $wifi.asking}
            onclick={() => search.start()}
          >
            {#if $search.searching}
              <span class="spinner" aria-hidden="true"></span> Searching…
            {:else}
              Search again
            {/if}
          </button>
        </div>
        {#if $search.found?.length}
          <div class="part" transition:fold>
            <Nearby found={$search.found} chosen={ssid} current={network.wifi} disabled={$wifi.asking} onpick={pick} />
          </div>
        {/if}
        <label class="setting">
          <span>Name, picked or typed</span>
          <input
            bind:value={ssid}
            class="input"
            type="text"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            aria-invalid={wrongName !== null}
            disabled={$wifi.asking}
          />
        </label>
        {#if wrongName}
          <p class="wrong" transition:fold>{wrongName}</p>
        {/if}
        <label class="setting">
          <span>No password</span>
          <input type="checkbox" bind:checked={open} disabled={$wifi.asking} />
        </label>
        {#if !open}
          <div class="part" transition:fold>
            <!-- Hidden by its style, not its type: a password manager would take a password field for the page's own,
               and may save it over that. -->
            <label class="setting">
              <span>Its password</span>
              <input
                bind:this={secret}
                bind:value={password}
                class={['input', { dotted: !shown }]}
                type="text"
                autocomplete="off"
                autocapitalize="off"
                spellcheck="false"
                data-1p-ignore
                data-lpignore="true"
                aria-invalid={wrongPassword !== null}
                disabled={$wifi.asking}
              />
            </label>
            {#if wrongPassword}
              <p class="wrong" transition:fold>{wrongPassword}</p>
            {/if}
            <label class="setting">
              <span>Show password</span>
              <input type="checkbox" bind:checked={shown} disabled={$wifi.asking} />
            </label>
          </div>
        {/if}
        <p class="hint">
          The coordinator leaves “{network.wifi ?? ''}” and tries this one, on 2.4 GHz. It keeps it only once this page
          is opened over it, within 5 minutes; otherwise it goes back. Heating goes on meanwhile.
        </p>
        {#if $wifi.error}
          <p class="failed" transition:fold role="alert">{$wifi.error}</p>
        {/if}
        <div class="buttons">
          <button type="submit" class="button primary" disabled={!ready || !live || $wifi.asking}>
            {#if $wifi.asking}<span class="spinner" aria-hidden="true"></span> Asking…{:else}Try this Wi-Fi{/if}
          </button>
          <button type="button" class="button" disabled={$wifi.asking} onclick={cancel}>Cancel</button>
        </div>
      </form>
    {:else}
      <div class="part" transition:fold>
        {#if $wifi.error}
          <p class="failed" transition:fold role="alert">{$wifi.error}</p>
        {:else if network.tried}
          <p class={network.tried.outcome === 'kept' ? 'hint' : 'failed'} transition:fold role="status">
            {triedWords(network.tried, network.wifi)}
          </p>
        {/if}
        <div class="buttons">
          <button type="button" class="button" disabled={!live} onclick={begin}>Change Wi-Fi…</button>
        </div>
      </div>
    {/if}

    <label class="setting time">
      <span>Time server</span>
      <input
        class="input"
        type="text"
        placeholder="The network’s own"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        aria-invalid={wrongNtp !== null}
        disabled={!live || $draft.saving}
        value={ntp}
        oninput={(event) => {
          draft.edit({ ntp: event.currentTarget.value });
        }}
      />
    </label>
    {#if wrongNtp}
      <p class="wrong" transition:fold>{wrongNtp}</p>
    {/if}
    <p class="hint">{ntpWords(network)}</p>
    {#if $draft.changed}
      <DraftBar
        what="The time server was"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        locked={!live || $draft.saving || wrongNtp !== null}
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
  .value {
    overflow-wrap: anywhere;
    text-align: right;
  }
  /* The labels give way in a narrow card, not the fields. */
  .setting > .input {
    flex: none;
  }
  .dotted {
    -webkit-text-security: disc;
  }
  .time {
    margin-top: 16px;
  }
  .trying {
    margin: 12px 0;
    padding: 12px 14px;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 12px;
  }
  .trying p {
    margin: 8px 0 0;
    color: var(--muted);
    font-size: 14px;
  }
  .wrong {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--wait);
  }
  .failed {
    margin: 10px 0 0;
    font-size: 14px;
    color: var(--bad);
  }
  .buttons {
    margin-top: 16px;
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
  }
</style>
