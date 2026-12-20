<!-- The page with a session: the header with the link's state, then the house as the feed shows it:
     every zone's room, the root, the tree of devices. Updates and the configuration join it as views
     of their own (docs/notes/admin-page.md, "The order of work"). -->
<script lang="ts">
  import { flip } from 'svelte/animate';
  import { fade, fly } from 'svelte/transition';

  import { logout } from '../lib/api.ts';
  import type { View } from '../lib/link.ts';
  import { showVersion } from '../lib/messages.ts';
  import { heating as heats } from '../lib/format.ts';
  import { drift, rootNow, span } from '../lib/time.ts';
  import { zonesInOrder } from '../lib/tree.ts';
  import Devices from './Devices.svelte';
  import Mark from './Mark.svelte';
  import Status from './Status.svelte';
  import ZoneCard from './ZoneCard.svelte';

  let { view, now, onretry, onloggedout }: { view: View; now: number; onretry: () => void; onloggedout: () => void } =
    $props();

  let menu = $state(false);
  let confirming = $state(false);
  let leaving = $state(false);

  let live = $derived(view.status.kind === 'live');
  let rootTime = $derived(rootNow(view.clock, now));
  let off = $derived(drift(view.clock));
  let clockKnown = $derived(view.clock !== null);
  let zones = $derived(zonesInOrder(view.house.zones));
  let heating = $derived(zones.filter(heats).length);

  const time = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const date = new Intl.DateTimeFormat(undefined, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  /** Why the last logout failed, shown in the menu until it closes. */
  let failed = $state<string | null>(null);

  async function out(everywhere: boolean) {
    leaving = true;
    failed = null;
    const result = await logout(everywhere);
    leaving = false;
    if (result.kind === 'failed') {
      // Nobody was logged out: say so rather than show the login as if it had worked.
      failed = `Nobody was logged out: ${result.reason}`;
      return;
    }
    menu = false;
    confirming = false;
    onloggedout();
  }

  function closeMenu(event: MouseEvent) {
    if (menu && !(event.target as Element).closest('.account')) {
      menu = false;
      confirming = false;
      failed = null;
    }
  }
</script>

<svelte:window onclick={closeMenu} />

<header>
  <div class="brand">
    <Mark size={30} />
    <span>heatbus</span>
  </div>
  <div class="right">
    <Status status={view.status} {now} {onretry} />
    <div class="account">
      <button type="button" class="ghost" aria-expanded={menu} onclick={() => (menu = !menu)}>Account</button>
      {#if menu}
        <div class="menu" transition:fly={{ y: -6, duration: 180 }}>
          {#if confirming}
            <p>Every browser logged in to this page will have to log in again.</p>
            <button type="button" class="danger" disabled={leaving} onclick={() => out(true)}>
              Log out everywhere
            </button>
            <button type="button" disabled={leaving} onclick={() => (confirming = false)}>Cancel</button>
          {:else}
            <button type="button" disabled={leaving} onclick={() => out(false)}>Log out</button>
            <button type="button" disabled={leaving} onclick={() => (confirming = true)}> Log out everywhere… </button>
          {/if}
          {#if failed}
            <p class="failed" role="alert">{failed}</p>
          {/if}
        </div>
      {/if}
    </div>
  </div>
</header>

<main class={{ stale: !live }}>
  {#if view.hello}
    <section class="rooms">
      <div class="heading">
        <h2>Rooms</h2>
        {#if zones.length > 0}
          <span class="summary" in:fade>
            {heating === 0 ? 'None heating' : `${String(heating)} of ${String(zones.length)} heating`}
          </span>
        {/if}
      </div>
      <div class="grid">
        {#each zones as zone, i (zone.zone)}
          <div animate:flip={{ duration: 400 }} in:fly={{ y: 14, duration: 500, delay: 40 * i }} out:fade>
            <ZoneCard {zone} history={view.house.history.get(zone.zone) ?? []} {now} />
          </div>
        {:else}
          <p class="empty">No zone is in use yet.</p>
        {/each}
      </div>
    </section>

    <div class="lower">
      <section class="card root" in:fly={{ y: 14, duration: 500 }}>
        <div class="label">The root coordinator</div>
        {#if rootTime !== null}
          <div class="time figures">{time.format(rootTime)}</div>
          <div class="date">{date.format(rootTime)}</div>
          {#if off}
            <div class="note" transition:fade>Its clock is {off}.</div>
          {/if}
        {:else if clockKnown}
          <div class="time unset">--:--:--</div>
          <div class="date">Its clock is not set yet.</div>
        {:else}
          <div class="time unset">&nbsp;</div>
          <div class="date">&nbsp;</div>
        {/if}
        <dl>
          <div>
            <dt>Firmware</dt>
            <dd class="figures">{showVersion(view.hello.firmware)}</dd>
          </div>
          <div>
            <dt>Logged in</dt>
            <dd title={when.format(view.hello.login)}>{span(Math.max(0, now - view.hello.login))} ago</dd>
          </div>
        </dl>
      </section>

      <div class="devices" in:fly={{ y: 14, duration: 500, delay: 80 }}>
        <Devices devices={view.house.devices} zones={view.house.zones} />
      </div>

      <section class="card next" in:fly={{ y: 14, duration: 500, delay: 160 }}>
        <div class="label">Coming to this page</div>
        <ul>
          <li>Updates as they spread, device by device</li>
          <li>Zones, schedules and ports to set</li>
        </ul>
      </section>
    </div>
  {:else}
    <section class="card waiting" in:fade>
      <span class="spinner" aria-hidden="true"></span>
      Opening the live feed…
    </section>
  {/if}
</main>

<style>
  header {
    position: sticky;
    top: 0;
    z-index: 2;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 14px clamp(16px, 4vw, 40px);
    backdrop-filter: blur(12px);
    background: color-mix(in srgb, var(--bg) 70%, transparent);
    border-bottom: 1px solid var(--line);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 17px;
    font-weight: 650;
    letter-spacing: -0.01em;
  }
  .right {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .account {
    position: relative;
  }
  .ghost {
    height: 30px;
    padding: 0 12px;
    font-size: 13px;
    font-weight: 550;
    background: none;
    border: 1px solid var(--line);
    border-radius: 999px;
    cursor: pointer;
  }
  .ghost:hover {
    background: var(--surface);
  }
  .menu {
    position: absolute;
    right: 0;
    top: calc(100% + 8px);
    width: 240px;
    padding: 6px;
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 14px;
    box-shadow: var(--shadow);
  }
  .menu p {
    margin: 6px 10px 8px;
    font-size: 13px;
    color: var(--muted);
  }
  .menu button {
    padding: 9px 10px;
    text-align: left;
    background: none;
    border: 0;
    border-radius: 8px;
    cursor: pointer;
  }
  .menu button:hover:not(:disabled) {
    background: var(--surface-2);
  }
  .menu .failed {
    color: var(--bad);
  }
  .menu .danger {
    color: var(--bad);
    font-weight: 600;
  }

  main {
    max-width: 1180px;
    margin: 0 auto;
    padding: clamp(20px, 4vw, 40px);
    display: flex;
    flex-direction: column;
    gap: 28px;
    transition:
      opacity 0.6s,
      filter 0.6s;
  }
  main.stale {
    opacity: 0.6;
    filter: saturate(0.4);
  }
  .heading {
    display: flex;
    align-items: baseline;
    gap: 12px;
    margin-bottom: 14px;
  }
  h2 {
    margin: 0;
    font-size: 22px;
    font-weight: 650;
    letter-spacing: -0.01em;
  }
  .summary {
    color: var(--muted);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: 18px;
  }
  .empty {
    margin: 0;
    color: var(--muted);
  }
  .lower {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
    gap: 20px;
    align-items: start;
  }
  .devices {
    grid-row: span 2;
  }
  .card {
    padding: 24px;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
  }
  .label {
    font-size: 12px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .time {
    margin-top: 14px;
    font-size: clamp(44px, 7vw, 60px);
    font-weight: 300;
    letter-spacing: -0.03em;
    line-height: 1.05;
  }
  .time.unset {
    color: var(--faint);
  }
  .date {
    margin-top: 4px;
    color: var(--muted);
  }
  .note {
    margin-top: 12px;
    padding: 8px 12px;
    font-size: 13px;
    color: var(--wait);
    background: color-mix(in srgb, var(--wait) 10%, transparent);
    border-radius: 8px;
  }
  dl {
    margin: 24px 0 0;
    display: grid;
    grid-template-columns: repeat(2, 1fr);
    gap: 12px;
    padding-top: 18px;
    border-top: 1px solid var(--line);
  }
  dt {
    font-size: 12px;
    color: var(--muted);
  }
  dd {
    margin: 2px 0 0;
    font-weight: 550;
  }
  .next ul {
    margin: 14px 0 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 10px;
    color: var(--muted);
  }
  .next li {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .next li::before {
    content: '';
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: linear-gradient(135deg, var(--warm-2), var(--warm));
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
</style>
