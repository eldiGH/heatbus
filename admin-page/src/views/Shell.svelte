<!-- The page with a session: the header with the navigation and the link's state, and the view the address names
     (`lib/route.ts`): the rooms, the devices, updates, the settings, or one room's or device's own page. On a
     narrow screen the navigation is a bar along the bottom, under the thumb. -->
<script lang="ts">
  import { tick } from 'svelte';
  import { fade } from 'svelte/transition';

  import { attention, worst } from '../lib/attention.ts';
  import type { CertificateResult, LogoutResult, PasswordResult } from '../lib/api.ts';
  import type { Command, Outcome } from '../lib/control.ts';
  import type { View } from '../lib/link.ts';
  import type { WifiTrial } from '../lib/network.ts';
  import { Places } from '../lib/places.ts';
  import type { Backups } from '../lib/restore.ts';
  import { updateTroubles } from '../lib/updates.ts';
  import type { Upload } from '../lib/upload.ts';
  import { SECTIONS, type Section, href, parse, sectionOf } from '../lib/route.ts';
  import Device from './Device.svelte';
  import Devices from './Devices.svelte';
  import Icon from './Icon.svelte';
  import Mark from './Mark.svelte';
  import Room from './Room.svelte';
  import Rooms from './Rooms.svelte';
  import Settings from './Settings.svelte';
  import Status from './Status.svelte';
  import Updates from './Updates.svelte';

  let {
    view,
    now,
    ask,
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
    now: number;
    /** Ask the root for a command (`Link.ask`). */
    ask: (command: Command) => Promise<Outcome>;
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

  const NAMES: Record<Section, string> = {
    rooms: 'Rooms',
    devices: 'Devices',
    updates: 'Updates',
    settings: 'Settings',
  };

  let route = $state(parse(location.hash));
  let section = $derived(sectionOf(route));
  let live = $derived(view.status.kind === 'live');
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

  const places = new Places();

  function moved() {
    places.leave(route, window.scrollY);
    route = parse(location.hash);
    const top = places.arrive(route);
    void tick().then(() => {
      window.scrollTo({ top });
    });
  }
</script>

<svelte:window onhashchange={moved} />

{#snippet tabs()}
  {#each SECTIONS as name (name)}
    <a href={href({ view: name })} aria-current={section === name ? 'page' : undefined}>
      <span class="icon">
        <Icon {name} />
        {#if name === 'rooms' && alarm}
          <span class="dot {alarm}" transition:fade></span>
        {:else if name === 'updates' && updateAlarm}
          <span class="dot {updateAlarm}" transition:fade></span>
        {/if}
      </span>
      {NAMES[name]}
    </a>
  {/each}
{/snippet}

<header>
  <a class="brand" href={href({ view: 'rooms' })}>
    <Mark size={30} />
    <span>heatbus</span>
  </a>
  <nav class="top" aria-label="Sections">{@render tabs()}</nav>
  <Status status={view.status} {now} {onretry} />
</header>

<main class={{ stale: !live }}>
  {#if view.hello}
    {#key href(route)}
      <div class="view" in:fade={{ duration: 200 }}>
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
          />
        {:else if route.view === 'devices'}
          <Devices house={view.house} {now} />
        {:else if route.view === 'device'}
          <Device path={route.path} {view} {now} {live} {ask} />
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
    <section class="card waiting" in:fade>
      <span class="spinner" aria-hidden="true"></span>
      Opening the live feed…
    </section>
  {/if}
</main>

<nav class="bottom" aria-label="Sections">{@render tabs()}</nav>

<style>
  header {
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
  nav a {
    display: flex;
    align-items: center;
    color: var(--muted);
    font-weight: 550;
    transition:
      color 0.2s,
      background 0.2s;
  }
  nav a:hover,
  nav a[aria-current] {
    color: var(--text);
  }
  .icon {
    position: relative;
    display: block;
  }
  .icon .dot {
    position: absolute;
    top: -2px;
    right: -4px;
    width: 8px;
    height: 8px;
    box-shadow: 0 0 0 2px var(--bg);
  }
  .top {
    display: flex;
    gap: 4px;
    margin-right: auto;
  }
  .top a {
    gap: 8px;
    padding: 6px 12px;
    font-size: 14px;
    border-radius: 999px;
  }
  .top a[aria-current] {
    background: var(--surface);
    box-shadow: 0 0 0 1px var(--line);
  }
  .bottom {
    display: none;
  }

  main {
    max-width: 1180px;
    margin: 0 auto;
    padding: clamp(18px, 4vw, 36px) clamp(16px, 4vw, 40px);
    transition:
      opacity 0.6s,
      filter 0.6s;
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
      position: fixed;
      inset: auto 0 0;
      z-index: 2;
      display: grid;
      grid-template-columns: repeat(4, 1fr);
      padding: 6px 8px calc(6px + env(safe-area-inset-bottom));
      backdrop-filter: blur(14px);
      background: color-mix(in srgb, var(--bg) 92%, transparent);
      border-top: 1px solid var(--line);
    }
    .bottom a {
      flex-direction: column;
      gap: 3px;
      padding: 6px 0 4px;
      font-size: 11.5px;
      border-radius: 12px;
    }
    .bottom a[aria-current] {
      color: var(--warm);
    }
    main {
      padding-bottom: calc(84px + env(safe-area-inset-bottom));
    }
  }
</style>
