<!-- The login: the app's first view without a session (docs/notes/admin-page.md).
     The password goes as a form to `POST /login`, which sets the cookie. -->
<script lang="ts">
  import { onDestroy, tick } from 'svelte';

  import { login } from '../lib/api.ts';
  import { countdown } from '../lib/time.ts';
  import Mark from './Mark.svelte';

  let { onlogin }: { onlogin: () => void } = $props();

  let password = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let shake = $state(0);
  /** While wrong passwords are being waited out: the page's ms when the next may go. */
  let waitUntil = $state<number | null>(null);
  let now = $state(Date.now());
  let input: HTMLInputElement | undefined = $state();
  /** Whether the password is shown as it is typed. */
  let shown = $state(false);

  const timer = setInterval(() => {
    now = Date.now();
    if (waitUntil !== null && now >= waitUntil) {
      waitUntil = null;
      error = null;
      void focus();
    }
  }, 250);
  onDestroy(() => {
    clearInterval(timer);
  });

  /** Focus the password, once the view has caught up. */
  async function focus() {
    await tick();
    input?.focus();
  }

  let waiting = $derived(waitUntil !== null);
  let seconds = $derived(waitUntil === null ? 0 : Math.max(1, Math.ceil((waitUntil - now) / 1000)));

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (busy || waiting || !password) return;
    busy = true;
    shown = false;
    error = null;
    const result = await login(password);
    busy = false;
    switch (result.kind) {
      case 'ok':
        password = '';
        onlogin();
        return;
      case 'wrong':
        error = 'That is not the password.';
        break;
      case 'wait':
        waitUntil = Date.now() + result.seconds * 1000;
        now = Date.now();
        error = 'Too many wrong passwords.';
        break;
      case 'refused':
        error = result.reason;
        break;
      case 'unreachable':
        error = 'The coordinator does not answer.';
        break;
    }
    shake += 1;
    password = '';
    void focus();
  }
</script>

<main>
  {#key shake}
    <form class={['card', { shake: shake > 0 }]} onsubmit={submit}>
      <Mark size={52} draw={shake === 0} />
      <h1>heatbus</h1>
      <p class="lead">The heating's admin page</p>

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
      <label>
        <span>Password</span>
        <input
          bind:this={input}
          bind:value={password}
          {...{ type: shown ? 'text' : 'password' }}
          autocapitalize="off"
          spellcheck="false"
          name="password"
          autocomplete="current-password"
          required
          disabled={busy || waiting}
        />
      </label>
      <label class="show">
        <input type="checkbox" bind:checked={shown} />
        Show password
      </label>

      <button type="submit" disabled={busy || waiting || !password}>
        {#if busy}
          <span class="spinner" aria-hidden="true"></span> Checking
        {:else if waiting}
          <span class="figures">Wait {countdown(seconds)}</span>
        {:else}
          Log in
        {/if}
      </button>

      <p class="error" role="alert">{error ?? ''}</p>
    </form>
  {/key}
</main>

<style>
  main {
    min-height: 100dvh;
    display: grid;
    place-items: center;
    padding: 24px;
  }
  .card {
    width: min(360px, 100%);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 40px 32px 20px;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
    animation: rise 0.6s var(--ease) both;
  }
  .shake {
    animation: shake 0.42s var(--ease) both;
  }
  h1 {
    margin: 16px 0 0;
    font-size: 26px;
    font-weight: 650;
    letter-spacing: -0.02em;
  }
  .lead {
    margin: 0 0 24px;
    color: var(--muted);
  }
  label:not(.show) {
    align-self: stretch;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 13px;
    font-weight: 550;
    color: var(--muted);
  }
  .show {
    align-self: flex-start;
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 10px;
    font-size: 13px;
    color: var(--muted);
    cursor: pointer;
  }
  .show input {
    margin: 0;
    cursor: inherit;
  }
  label:not(.show) input {
    padding: 11px 14px;
    font-size: 16px;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-small);
    outline: none;
    transition:
      border-color var(--quick) var(--ease),
      box-shadow var(--quick) var(--ease);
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
  label:not(.show) input:focus {
    border-color: var(--warm);
    box-shadow: 0 0 0 4px rgb(229 86 43 / 15%);
  }
  /* While the password is checked or a wait runs: dimmed, not the browser's grey. */
  label:not(.show) input:disabled {
    opacity: 0.5;
    color: var(--muted);
    background: var(--surface-2);
  }
  button {
    align-self: stretch;
    margin-top: 16px;
    padding: 11px;
    display: flex;
    gap: 8px;
    align-items: center;
    justify-content: center;
    font-weight: 600;
    color: #fff;
    background: linear-gradient(135deg, var(--warm-2), var(--warm));
    border: 0;
    border-radius: var(--radius-small);
    cursor: pointer;
    transition:
      transform var(--quick) var(--ease),
      opacity var(--quick) var(--ease),
      filter var(--quick) var(--ease);
  }
  button:hover:not(:disabled) {
    filter: brightness(1.05);
  }
  button:active:not(:disabled) {
    transform: scale(0.98);
  }
  button:disabled {
    opacity: 0.55;
    cursor: default;
  }
  .error {
    min-height: 1.5em;
    margin: 12px 0 0;
    font-size: 13px;
    color: var(--bad);
    text-align: center;
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(12px) scale(0.98);
    }
  }
  @keyframes shake {
    0%,
    100% {
      transform: none;
    }
    20% {
      transform: translateX(-8px);
    }
    40% {
      transform: translateX(7px);
    }
    60% {
      transform: translateX(-4px);
    }
    80% {
      transform: translateX(2px);
    }
  }
</style>
