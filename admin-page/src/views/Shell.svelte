<!-- The page with a session: the header with the navigation and the link's state, and the view the address names
     (`lib/route.ts`): the rooms, the devices, updates, the settings, or one room's or device's own page. On a
     narrow screen the navigation is a bar along the bottom, under the thumb. -->
<script lang="ts">
  import { onMount, tick } from 'svelte';

  import { attention, worst } from '../lib/attention.ts';
  import type { CertificateResult, LogoutResult, PasswordResult } from '../lib/api.ts';
  import type { Command, Outcome } from '../lib/control.ts';
  import { type Drafts, pageName } from '../lib/drafts.ts';
  import type { View } from '../lib/link.ts';
  import type { WifiTrial } from '../lib/network.ts';
  import { Places } from '../lib/places.ts';
  import type { Backups } from '../lib/restore.ts';
  import { restarts, updateTroubles } from '../lib/updates.ts';
  import type { Upload } from '../lib/upload.ts';
  import { direction, href, opened, parse, sectionOf } from '../lib/route.ts';
  import Device from './Device.svelte';
  import Devices from './Devices.svelte';
  import Mark from './Mark.svelte';
  import Room from './Room.svelte';
  import Rooms from './Rooms.svelte';
  import Settings from './Settings.svelte';
  import Status from './Status.svelte';
  import Tabs from './Tabs.svelte';
  import Updates from './Updates.svelte';
  import type { Renewed } from '../lib/renew.ts';
  import { appear, fold } from './moves.ts';
  import { go } from './travel.ts';

  let {
    view,
    renewed,
    now,
    ask,
    drafts,
    upload,
    trial,
    backups,
    logOut,
    setPassword,
    setCertificate,
    onretry,
    onpasswordchanged,
    onloggedout,
  }: {
    view: View;
    /** Whether this page is the one the root serves (`lib/renew.ts`). */
    renewed: Renewed;
    now: number;
    /** Ask the root for a command (`Link.ask`). */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's drafts, kept there too. */
    drafts: Drafts;
    /** The page's one upload of a release, kept above the views. */
    upload: Upload;
    /** The page's one trial of another Wi-Fi, kept there too. */
    trial: WifiTrial;
    /** The page's backups, kept there too. */
    backups: Backups;
    /** Log this browser out, or every one (`lib/api.ts`). */
    logOut: (everywhere: boolean) => Promise<LogoutResult>;
    /** Change the password from `current` to `next` (`lib/api.ts`). */
    setPassword: (current: string, next: string) => Promise<PasswordResult>;
    /** Send the page's certificate, or go back to the root's own (`lib/api.ts`). */
    setCertificate: (pem: string | null) => Promise<CertificateResult>;
    onretry: () => void;
    onpasswordchanged: () => void;
    onloggedout: () => void;
  } = $props();

  let route = $state(parse(location.hash));
  let section = $derived(sectionOf(route));
  /** Whether the root takes what is asked: not either while the page loads itself again, its feed closed. */
  let live = $derived(view.status.kind === 'live' && renewed !== 'renewing');
  let restarting = $derived(restarts(view.status, view.house, now));
  /** The room whose page is shown, and its unit. */
  let room = $derived(route.view === 'room' ? view.house.zones.get(route.zone) : undefined);
  let roomUnit = $derived(room && room.unit !== null ? view.house.devices.get(room.unit) : undefined);
  /** The worst of what wants a look, shown on the rooms' tab from every view. */
  let alarm = $derived(worst(attention(view.house, view.clock).filter((item) => item.severity !== 'note')));

  /** The same for the updates alone, on their own tab. */
  let updateAlarm = $derived.by(() => {
    const severity = worst(updateTroubles(view.house));
    return severity === 'note' ? null : severity;
  });

  /** The other pages with something unsaved on them. */
  let unsaved = $derived($drafts.filter((page) => href(page) !== href(route)));

  let alarms = $derived({ rooms: alarm, updates: updateAlarm });

  const places = new Places();

  /** The view last asked for: the one shown (`route`) follows once the browser has its picture of the page. */
  let next = parse(location.hash);
  /** Whether the browser itself showed the change of view, as a phone does under a swipe back: not once more then. */
  let swiped = false;

  // The browser would put the old view's scroll where the next is to stand, before the page knows of the change.
  onMount(() => {
    history.scrollRestoration = 'manual';
  });

  function moved() {
    // From the view shown: one asked for and overtaken before that was never seen.
    const [from, to] = [route, parse(location.hash)];
    next = to;
    go({
      way: swiped ? 0 : direction(from, to),
      item: opened(from, to),
      change: async () => {
        // Overtaken by the next one before it was shown.
        if (next !== to) return;
        places.leave(route, window.scrollY);
        route = to;
        await tick();
        if (href(from) !== href(to)) drafts.leave(from);
        window.scrollTo({ top: places.arrive(to) });
      },
    });
    swiped = false;
  }
</script>

<svelte:window
  onpopstate={(event: PopStateEvent) => {
    swiped = event.hasUAVisualTransition;
  }}
  onhashchange={moved}
/>

<header>
  <a class="brand" href={href({ view: 'rooms' })}>
    <Mark size={30} />
    <span>heatbus</span>
  </a>
  <nav class="top" aria-label="Sections"><Tabs {section} {alarms} /></nav>
  <Status status={view.status} firmware={view.hello?.firmware.join('.') ?? null} {restarting} {now} {onretry} />
</header>

<!-- Outside `main`, which is dimmed meanwhile. -->
{#if restarting}
  <p class="bar" role="status" transition:fold>
    <span class="spinner" aria-hidden="true"></span>
    <span><b>The root is restarting.</b> This page finds it again by itself, usually within a minute.</span>
  </p>
{:else if renewed === 'renewing'}
  <p class="bar" role="status" transition:fold>
    <span class="spinner" aria-hidden="true"></span>
    <span><b>Loading the root's new page.</b></span>
  </p>
{:else if renewed === 'outdated'}
  <p class="bar" role="status" transition:fold>
    <span><b>The root has a newer page than this one.</b> Save what you are editing, then reload.</span>
    <button
      type="button"
      onclick={() => {
        location.reload();
      }}
    >
      Reload
    </button>
  </p>
{/if}

<main class={{ stale: !live }}>
  {#if view.hello}
    {#if unsaved.length > 0}
      <p class="unsaved" role="status" transition:fold>
        Not saved yet:
        {#each unsaved as page (href(page))}<a href={href(page)}>{pageName(view.house, page)}</a>{/each}
      </p>
    {/if}
    {#key href(route)}
      <div class="view" data-pieces>
        {#if route.view === 'rooms'}
          <Rooms {view} />
        {:else if route.view === 'room'}
          <Room
            zone={room}
            unit={roomUnit}
            house={view.house}
            history={view.house.history.get(route.zone) ?? []}
            marks={view.house.marks.get(route.zone)}
            unitMarks={roomUnit && view.house.marks.get(roomUnit.path)}
            {now}
            {live}
            {ask}
            {drafts}
          />
        {:else if route.view === 'devices'}
          <Devices house={view.house} {now} />
        {:else if route.view === 'device'}
          <Device path={route.path} {view} {now} {live} {ask} {drafts} />
        {:else if route.view === 'updates'}
          <Updates house={view.house} {now} {live} {ask} {upload} />
        {:else}
          <Settings
            hello={view.hello}
            house={view.house}
            clock={view.clock}
            {now}
            {live}
            {ask}
            {drafts}
            {trial}
            {backups}
            {logOut}
            {setPassword}
            {setCertificate}
            {onpasswordchanged}
            {onloggedout}
          />
        {/if}
      </div>
    {/key}
  {:else}
    <section class="card waiting" transition:appear>
      <span class="spinner" aria-hidden="true"></span>
      Opening the live feed…
    </section>
  {/if}
</main>

<nav class="bottom" aria-label="Sections"><Tabs {section} {alarms} /></nav>

<style>
  /* This and the bottom's navigation stay where they are as the page, `main`, changes under them (`app.css`). */
  header {
    view-transition-name: header;
    position: sticky;
    top: 0;
    z-index: 2;
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 12px clamp(16px, 4vw, 40px);
    backdrop-filter: blur(12px);
    background: color-mix(in srgb, var(--bg) 70%, transparent);
    border-bottom: 1px solid var(--line);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-right: auto;
    font-size: 17px;
    font-weight: 650;
    letter-spacing: -0.01em;
  }
  .top {
    margin-right: auto;
  }
  .bottom {
    display: none;
  }

  main {
    view-transition-name: page;
    max-width: 1180px;
    margin: 0 auto;
    padding: clamp(18px, 4vw, 36px) clamp(16px, 4vw, 40px);
    transition:
      opacity var(--slow) var(--ease),
      filter var(--slow) var(--ease);
  }
  main.stale {
    opacity: 0.6;
    filter: saturate(0.4);
  }
  .view {
    display: flex;
    flex-direction: column;
    gap: 20px;
  }
  .bar {
    /* Under the header, which is 55 px high, also where the page is scrolled. */
    position: sticky;
    top: 55px;
    z-index: 1;
    margin: 0;
    padding: 14px clamp(16px, 4vw, 40px);
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 14px;
    font-size: 16px;
    background: color-mix(in srgb, var(--warm) 22%, var(--bg));
    border-bottom: 2px solid var(--warm);
  }
  .bar button {
    flex: none;
    padding: 8px 16px;
    font: inherit;
    font-weight: 550;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius-small);
    cursor: pointer;
  }
  .bar .spinner {
    flex: none;
    width: 20px;
    height: 20px;
    color: var(--warm);
  }
  .unsaved {
    margin: 0 0 16px;
    padding: 9px 16px;
    display: flex;
    flex-wrap: wrap;
    gap: 2px 12px;
    font-size: 13.5px;
    color: var(--wait);
    background: color-mix(in srgb, var(--wait) 10%, transparent);
    border-radius: var(--radius-small);
  }
  .unsaved a {
    font-weight: 600;
    text-decoration: underline;
  }
  .waiting {
    display: flex;
    align-items: center;
    gap: 12px;
    color: var(--muted);
  }
  .spinner {
    width: 16px;
    height: 16px;
    border: 2px solid var(--line);
    border-top-color: var(--warm);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(1turn);
    }
  }

  @media (width < 720px) {
    .top {
      display: none;
    }
    .bottom {
      view-transition-name: bottom;
      position: fixed;
      inset: auto 0 0;
      z-index: 2;
      display: block;
      padding: 6px 8px calc(6px + env(safe-area-inset-bottom));
      backdrop-filter: blur(14px);
      background: color-mix(in srgb, var(--bg) 92%, transparent);
      border-top: 1px solid var(--line);
    }
    main {
      padding-bottom: calc(84px + env(safe-area-inset-bottom));
    }
  }
</style>
