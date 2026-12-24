<!-- The admin page (docs/notes/admin-page.md): the login without a session, the page with one,
     and between them the link to the root (`lib/link.ts`), which keeps the one feed open. -->
<script lang="ts">
  import { onDestroy } from 'svelte';

  import {
    changePassword,
    checkRelease,
    logout,
    pageServed,
    sendRelease,
    session,
    setCertificate as sendCertificate,
  } from './lib/api.ts';
  import { Away } from './lib/away.ts';
  import { type Command, after } from './lib/control.ts';
  import { Drafts } from './lib/drafts.ts';
  import { Link, MAX_WAIT_MS, type View } from './lib/link.ts';
  import { TRIAL_WAIT_MS, WifiTrial } from './lib/network.ts';
  import { Renewal, pageId } from './lib/renew.ts';
  import { Backups } from './lib/restore.ts';
  import { Upload } from './lib/upload.ts';
  import Shell from './views/Shell.svelte';
  import { appear } from './views/moves.ts';
  import Login from './views/Login.svelte';
  import Mark from './views/Mark.svelte';
  import { span } from './lib/time.ts';

  const feed = `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/feed`;
  /** Settles once the last feed's socket is closed, the root having answered the close. */
  let closed = Promise.resolve();
  const link = new Link({
    session,
    open: (on) => {
      const socket = new WebSocket(feed);
      socket.onmessage = (event) => {
        on.message(event.data);
      };
      closed = new Promise((resolve) => {
        socket.onclose = (event) => {
          resolve();
          on.close(event.code);
        };
      });
      return socket;
    },
    now: () => Date.now(),
    after,
  });
  link.start();
  const ask = (command: Command) => link.ask(command);
  // Both over HTTP, for the cookie: in the feed's place.
  const logOut = (everywhere: boolean) =>
    link.apart(
      () => logout(everywhere),
      ({ kind }) => kind === 'failed',
    );
  const setPassword = (current: string, next: string) =>
    link.apart(
      () => changePassword(current, next),
      ({ kind }) => kind !== 'ok' && kind !== 'ended',
    );
  // A certificate just changed may keep the feed from opening again: the card says so.
  const setCertificate = (pem: string | null) =>
    link.apart(
      () => sendCertificate(pem),
      ({ kind }) => kind !== 'ended',
    );
  const drafts = new Drafts({ ask, reached: () => link.reached(), after });
  onDestroy(
    link.subscribe(({ status, house }) => {
      if (status.kind === 'login') drafts.clear();
      else drafts.feed(house, status.kind === 'live');
    }),
  );
  const upload = new Upload({
    check: checkRelease,
    send: sendRelease,
    stop: async () => {
      const outcome = await ask({ type: 'release_stop' });
      if (outcome.kind === 'done') return 'stopped';
      return outcome.kind === 'refused' ? 'late' : 'lost';
    },
  });

  /** Have the browser keep `text` as the file `name`. */
  function download(name: string, text: string) {
    const url = URL.createObjectURL(new Blob([text], { type: 'application/toml' }));
    const a = document.createElement('a');
    a.href = url;
    a.download = name;
    a.click();
    // Only once the browser has begun with it.
    after(60_000, () => {
      URL.revokeObjectURL(url);
    });
  }
  const backups = new Backups({
    ask: (command, dry) => link.ask(command, dry),
    house: () => $link.house,
    save: download,
    after,
    now: () => new Date(),
  });

  const trial = new WifiTrial(ask, () => Date.now());
  onDestroy(
    link.subscribe((view) => {
      trial.feed(view.status.kind === 'live', view.house.network);
    }),
  );
  onDestroy(
    trial.subscribe(({ trying }) => {
      link.waitAtMost(trying ? TRIAL_WAIT_MS : MAX_WAIT_MS);
    }),
  );

  /** The page's clock, for what ticks: the root's time, waits, ages. */
  let now = $state(Date.now());
  const timer = setInterval(() => (now = Date.now()), 250);
  onDestroy(() => {
    clearInterval(timer);
  });

  /** Whether something goes on that needs the feed: a release being sent, a backup restored. */
  const underWay = () => $upload.kind === 'sending' || $backups.kind === 'restoring';
  /** Whether leaving the page now would lose something: that, or something unsaved. */
  const busy = () => underWay() || $drafts.length > 0;

  // The browser asks before it leaves such a page.
  function leaving(event: BeforeUnloadEvent) {
    if (busy()) event.preventDefault();
  }

  const sleep = (ms: number) => new Promise<void>((resolve) => after(ms, resolve));
  const RENEWED = 'heatbus-renewed-for';
  const loaded = [...document.querySelectorAll('script[src], link[rel="stylesheet"]')];
  const renewal = new Renewal({
    own: pageId(loaded.map((part) => part.getAttribute('src') ?? part.getAttribute('href'))),
    busy,
    tried: () => sessionStorage.getItem(RENEWED),
    remember: (page) => {
      sessionStorage.setItem(RENEWED, page);
    },
    leave: () => {
      link.stop();
      // Where the root does not answer the close, not for long.
      return Promise.race([closed, sleep(1000)]);
    },
    ready: pageServed,
    wait: () => sleep(2000),
    reload: () => {
      location.reload();
    },
    back: () => {
      link.start();
    },
  });

  // Hidden, the page gives its connection back after a while: what is unsaved stays.
  const away = new Away({
    // The renewal closes the feed itself, and opens it again where the reload does not come.
    needed: () => underWay() || $renewal === 'renewing',
    close: () => {
      link.pause();
    },
    open: () => {
      link.start();
    },
    after,
  });
  function looked() {
    if (document.visibilityState === 'hidden') away.hidden();
    // Back in view after a laptop slept: try at once rather than at the next retry.
    else if (!away.shown()) link.retryNow();
  }
  // Opened in a tab behind, nobody has looked at it yet.
  if (document.visibilityState === 'hidden') away.hidden();

  let hello: View['hello'] = null;
  onDestroy(
    link.subscribe((view) => {
      if (view.hello === hello) return;
      hello = view.hello;
      if (hello) renewal.opened(hello.page);
    }),
  );

  let kind = $derived($link.status.kind);
  let screen = $derived.by(() => {
    if (kind === 'checking') return 'splash';
    if (kind === 'login') return 'login';
    // Before the feed ever opened there is nothing of the root to show.
    if ((kind === 'lost' || kind === 'unavailable') && !$link.hello) return 'waiting';
    return 'home';
  });
  let retryIn = $derived(
    $link.status.kind === 'lost' || $link.status.kind === 'unavailable'
      ? Math.max(0, Math.ceil(($link.status.retryAt - now) / 1000))
      : 0,
  );
</script>

<!-- Left or loaded again, the page gives its connection back; kept by the browser and shown again, it begins anew. -->
<svelte:window
  onbeforeunload={leaving}
  onpagehide={() => {
    link.stop();
  }}
  onpageshow={(event: PageTransitionEvent) => {
    if (event.persisted) link.start();
  }}
/>
<svelte:document onvisibilitychange={looked} />

{#key screen}
  <div class="screen" in:appear>
    {#if screen === 'splash'}
      <div class="center"><Mark size={52} draw /></div>
    {:else if screen === 'login'}
      <Login
        onlogin={() => {
          link.loggedIn();
        }}
      />
    {:else if screen === 'waiting'}
      <div class="center">
        <div class="card">
          <Mark size={44} />
          {#if $link.status.kind === 'unavailable'}
            <h1>The coordinator is not ready</h1>
            <p>{$link.status.reason}</p>
          {:else if $link.status.kind === 'lost'}
            <h1>The coordinator does not answer</h1>
            <p>For {span(now - $link.status.since)} now.</p>
          {/if}
          <button
            type="button"
            onclick={() => {
              link.retryNow();
            }}
          >
            {retryIn > 0 ? `Trying again in ${retryIn} s` : 'Trying…'}
          </button>
        </div>
      </div>
    {:else}
      <Shell
        view={$link}
        renewed={$renewal}
        {now}
        {ask}
        {drafts}
        {upload}
        {backups}
        {trial}
        {logOut}
        {setPassword}
        {setCertificate}
        onretry={() => {
          link.retryNow();
        }}
        onpasswordchanged={() => {
          link.loggedIn();
        }}
        onloggedout={() => {
          link.loggedOut();
        }}
      />
    {/if}
  </div>
{/key}

<style>
  .screen {
    min-height: 100dvh;
    /* What comes in from the right would make the page wider for the while. */
    overflow-x: clip;
  }
  .center {
    min-height: 100dvh;
    display: grid;
    place-items: center;
    padding: 24px;
  }
  .card {
    width: min(400px, 100%);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    padding: 36px 32px 28px;
    text-align: center;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
  }
  h1 {
    margin: 16px 0 0;
    font-size: 20px;
    font-weight: 650;
  }
  p {
    margin: 0;
    color: var(--muted);
  }
  button {
    margin-top: 18px;
    padding: 9px 16px;
    font-size: 14px;
    font-variant-numeric: tabular-nums;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 999px;
    cursor: pointer;
  }
</style>
