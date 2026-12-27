<!-- The settings: the rooms' groups (`Groups.svelte`), the weeks that rooms share (`SharedWeeks.svelte`), what the room units' glass shows (`Glass.svelte`), its actuators' type (`Actuators.svelte`), the time zone (`Clock.svelte`), the root's network (`Network.svelte`), its MQTT
     broker (`Mqtt.svelte`), the page's certificate (`Certificate.svelte`), backups (`Backup.svelte`), the page's password
     (`Password.svelte`), this browser's session and how it ends (docs/notes/admin-page.md). -->
<script lang="ts">
  import type { CertificateResult, LogoutResult, PasswordResult } from '../lib/api.ts';
  import type { Command, Outcome } from '../lib/control.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import type { View } from '../lib/link.ts';
  import type { Hello } from '../lib/messages.ts';
  import { rootNow, span } from '../lib/time.ts';
  import type { WifiTrial } from '../lib/network.ts';
  import type { Backups } from '../lib/restore.ts';
  import type { House } from '../lib/tree.ts';
  import Actuators from './Actuators.svelte';
  import Backup from './Backup.svelte';
  import Certificate from './Certificate.svelte';
  import Clock from './Clock.svelte';
  import Glass from './Glass.svelte';
  import Groups from './Groups.svelte';
  import Mqtt from './Mqtt.svelte';
  import Network from './Network.svelte';
  import Password from './Password.svelte';
  import SharedWeeks from './SharedWeeks.svelte';
  import { fold } from './moves.ts';

  let {
    hello,
    house,
    clock,
    now,
    live,
    ask,
    drafts,
    trial,
    backups,
    logOut,
    setPassword,
    setCertificate,
    onpasswordchanged,
    onloggedout,
  }: {
    hello: Hello;
    house: House;
    /** The root's clock as it last came. */
    clock: View['clock'];
    now: number;
    /** Whether the feed is open. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
    /** The page's one trial of another Wi-Fi. */
    trial: WifiTrial;
    /** The page's backups. */
    backups: Backups;
    /** Log this browser out, or every one (`lib/api.ts`). */
    logOut: (everywhere: boolean) => Promise<LogoutResult>;
    /** Change the password from `current` to `next` (`lib/api.ts`). */
    setPassword: (current: string, next: string) => Promise<PasswordResult>;
    /** Send the page's certificate, or go back to the root's own (`lib/api.ts`). */
    setCertificate: (pem: string | null) => Promise<CertificateResult>;
    onpasswordchanged: () => void;
    onloggedout: () => void;
  } = $props();

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  let confirming = $state(false);
  let leaving = $state(false);
  /** Why the last logout failed. */
  let failed = $state<string | null>(null);

  async function out(everywhere: boolean) {
    leaving = true;
    failed = null;
    const result = await logOut(everywhere);
    leaving = false;
    if (result.kind === 'failed') {
      // Nobody was logged out: say so rather than show the login as if it had worked.
      failed = `Nobody was logged out: ${result.reason}`;
      return;
    }
    confirming = false;
    onloggedout();
  }
</script>

<h1 class="page-title">Settings</h1>

<Groups {house} {live} {drafts} />
<SharedWeeks {house} {live} {ask} />
<Glass {live} {drafts} />
<Actuators {house} {live} {drafts} />
<Clock {live} {drafts} />
<Network network={house.network} {trial} {now} {live} {ask} {drafts} />
<Mqtt mqtt={house.mqtt} {live} {ask} {drafts} />
<Certificate certificate={house.certificate} rootNow={rootNow(clock, now)} {live} {setCertificate} {onloggedout} />
<Backup {backups} {live} />
<Password {now} {setPassword} {live} onchanged={onpasswordchanged} {onloggedout} />

<section class="card">
  <div class="label">This session</div>
  <p>Logged in {span(Math.max(0, now - hello.login))} ago, on {when.format(hello.login)}.</p>
  {#if confirming}
    <div class="part" transition:fold>
      <p class="warning">Every browser logged in to this page will have to log in again.</p>
      <div class="buttons">
        <button type="button" class="danger" disabled={leaving} onclick={() => out(true)}>Log out everywhere</button>
        <button type="button" disabled={leaving} onclick={() => (confirming = false)}>Cancel</button>
      </div>
    </div>
  {:else}
    <div class="buttons" transition:fold>
      <button type="button" disabled={leaving} onclick={() => out(false)}>Log out</button>
      <button type="button" disabled={leaving} onclick={() => (confirming = true)}>Log out everywhere…</button>
    </div>
  {/if}
  {#if failed}
    <p class="failed" transition:fold role="alert">{failed}</p>
  {/if}
</section>

<style>
  .page-title {
    margin: 0;
  }
  .card {
    max-width: 640px;
  }
  p {
    margin: 10px 0 0;
    color: var(--muted);
  }
  .buttons {
    margin-top: 16px;
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
  }
  button {
    padding: 8px 16px;
    font-size: 14px;
    font-weight: 550;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 999px;
    cursor: pointer;
  }
  button:hover:not(:disabled) {
    border-color: var(--faint);
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .danger,
  .failed {
    color: var(--bad);
  }
  .danger {
    font-weight: 600;
  }
</style>
