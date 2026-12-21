<!-- The page's password changed (`POST /password`, `lib/api.ts`): the current one, and the next twice. The browser
     that changes it stays logged in, with a new cookie, under which the app opens the feed again (`onchanged`). -->
<script lang="ts">
  import { tick } from 'svelte';

  import type { PasswordResult } from '../lib/api.ts';
  import { passwordError } from '../lib/password.ts';
  import { countdown } from '../lib/time.ts';
  import { fold } from './moves.ts';

  let {
    now,
    live,
    setPassword,
    onchanged,
    onloggedout,
  }: {
    now: number;
    /** Whether the feed is open: nothing is changed while it is not. */
    live: boolean;
    /** Change the password from `current` to `next` (`lib/api.ts`). */
    setPassword: (current: string, next: string) => Promise<PasswordResult>;
    /** The password is changed, and this browser has its new session's cookie. */
    onchanged: () => void;
    onloggedout: () => void;
  } = $props();

  let open = $state(false);
  /** Whether the passwords are shown as they are typed. */
  let shown = $state(false);
  let current = $state('');
  let next = $state('');
  let again = $state('');
  let busy = $state(false);
  let changed = $state(false);
  let error = $state<string | null>(null);
  /** While wrong passwords are being waited out: the page's ms when the next may go. */
  let waitUntil = $state<number | null>(null);
  let first: HTMLInputElement | undefined = $state();

  let waiting = $derived(waitUntil !== null && now < waitUntil);
  let seconds = $derived(waitUntil === null ? 0 : Math.max(1, Math.ceil((waitUntil - now) / 1000)));
  // Said once there is something to say it of.
  let wrongNext = $derived(next ? passwordError(next) : null);
  let wrongAgain = $derived(again && again !== next ? 'The two are not the same.' : null);
  let ready = $derived(current !== '' && next !== '' && !wrongNext && again === next);

  function clear() {
    current = '';
    next = '';
    again = '';
    shown = false;
    error = null;
  }

  async function begin() {
    open = true;
    changed = false;
    await tick();
    first?.focus();
  }

  function cancel() {
    open = false;
    clear();
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!ready || busy || waiting || !live) return;
    busy = true;
    shown = false;
    error = null;
    const result = await setPassword(current, next);
    busy = false;
    switch (result.kind) {
      case 'ok':
        changed = true;
        cancel();
        onchanged();
        return;
      case 'ended':
        onloggedout();
        return;
      case 'wrong':
        error = 'That is not the current password.';
        break;
      case 'wait':
        waitUntil = Date.now() + result.seconds * 1000;
        error = 'Too many wrong passwords. Nothing was changed.';
        break;
      case 'refused':
        error = `The password was not changed: ${result.reason}`;
        break;
      case 'unreachable':
        error = 'No answer came, so the password may be changed or not. If you have to log in again, try the new one.';
        return;
    }
    current = '';
    await tick();
    first?.focus();
  }
</script>

<section class="card">
  <div class="label">Password</div>
  {#if open}
    <form transition:fold onsubmit={submit}>
      <!-- For password managers: the page has one user. -->
      <input
        class="unseen"
        type="text"
        name="username"
        autocomplete="username"
        value="heatbus"
        tabindex="-1"
        readonly
      />
      <label class="setting">
        <span>Current password</span>
        <input
          bind:this={first}
          bind:value={current}
          class="input"
          {...{ type: shown ? 'text' : 'password' }}
          autocapitalize="off"
          spellcheck="false"
          name="password"
          autocomplete="current-password"
          disabled={busy}
        />
      </label>
      <label class="setting">
        <span>New password</span>
        <input
          bind:value={next}
          class="input"
          {...{ type: shown ? 'text' : 'password' }}
          autocapitalize="off"
          spellcheck="false"
          name="new"
          autocomplete="new-password"
          aria-invalid={wrongNext !== null}
          disabled={busy}
        />
      </label>
      {#if wrongNext}
        <p class="wrong" transition:fold>{wrongNext}</p>
      {/if}
      <label class="setting">
        <span>New password again</span>
        <input
          bind:value={again}
          class="input"
          {...{ type: shown ? 'text' : 'password' }}
          autocapitalize="off"
          spellcheck="false"
          name="again"
          autocomplete="new-password"
          aria-invalid={wrongAgain !== null}
          disabled={busy}
        />
      </label>
      {#if wrongAgain}
        <p class="wrong" transition:fold>{wrongAgain}</p>
      {/if}
      <label class="setting">
        <span>Show passwords</span>
        <input type="checkbox" bind:checked={shown} />
      </label>
      <p class="hint">Every other browser logged in to this page will have to log in again.</p>
      {#if error}
        <p class="failed" transition:fold role="alert">{error}</p>
      {/if}
      <div class="buttons">
        <button type="submit" class="button primary" disabled={!ready || busy || waiting || !live}>
          {#if busy}
            <span class="spinner" aria-hidden="true"></span> Changing…
          {:else if waiting}
            <span class="figures">Wait {countdown(seconds)}</span>
          {:else}
            Change password
          {/if}
        </button>
        <button type="button" class="button" disabled={busy} onclick={cancel}>Cancel</button>
      </div>
    </form>
  {:else}
    <div class="part" transition:fold>
      {#if changed}
        <p class="done" transition:fold role="status">The password is changed. Every other browser is logged out.</p>
      {/if}
      <div class="buttons">
        <button type="button" class="button" onclick={begin}>Change password…</button>
      </div>
    </div>
  {/if}
</section>

<style>
  .card {
    max-width: 640px;
  }
  form {
    margin-top: 6px;
  }
  /* The labels give way in a narrow card, not the fields. */
  .setting > .input {
    flex: none;
  }
  /* Out of sight but not `hidden`, which some password managers skip. */
  .unseen {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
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
  .done {
    margin: 10px 0 0;
    color: var(--muted);
  }
  .buttons {
    margin-top: 16px;
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
  }
</style>
