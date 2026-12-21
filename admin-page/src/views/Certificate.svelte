<!-- The certificate the page is served under (`lib/certificate.ts`): the root's, self-signed, or the owner's own, taken
     from its files and put back to the root's. Once it changed, this tab's exception for the old one, or its name, no
     longer holds, and its feed may not open again: so the card says where the page goes on. -->
<script lang="ts">
  import type { CertificateResult } from '../lib/api.ts';
  import { address, bundle, certificateTrouble, fingerprintWords, namesWords } from '../lib/certificate.ts';
  import type { Certificate } from '../lib/messages.ts';
  import { fold } from './moves.ts';

  let {
    certificate,
    rootNow,
    live,
    setCertificate,
    onloggedout,
  }: {
    /** `null` until the root told it. */
    certificate: Certificate | null;
    /** The root's clock, where it is set. */
    rootNow: number | null;
    /** Whether the feed is open. */
    live: boolean;
    /** Send the certificate and its key as PEM, or `null` to go back to the root's own (`lib/api.ts`). */
    setCertificate: (pem: string | null) => Promise<CertificateResult>;
    onloggedout: () => void;
  } = $props();

  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'long' });

  let input = $state<HTMLInputElement>();
  let busy = $state(false);
  let error = $state<string | null>(null);
  /** What the last change here came to. */
  let changed = $state<'taken' | 'back' | null>(null);
  let confirming = $state(false);

  let trouble = $derived(certificate && certificateTrouble(certificate, rootNow));
  let opens = $derived(certificate && address(certificate));

  async function set(pem: string | null): Promise<void> {
    busy = true;
    error = null;
    changed = null;
    confirming = false;
    const result = await setCertificate(pem);
    busy = false;
    switch (result.kind) {
      case 'ok':
        changed = pem === null ? 'back' : 'taken';
        break;
      case 'ended':
        onloggedout();
        break;
      case 'refused':
        error = `Nothing changed: ${result.reason}.`;
        break;
      case 'unreachable':
        error = 'The coordinator did not answer: it may have taken the change or not. Load this page again to see.';
    }
  }

  async function picked(): Promise<void> {
    const files = [...(input?.files ?? [])];
    let made: ReturnType<typeof bundle>;
    try {
      // No such file is near as large: one picked by mistake is not read whole.
      const read = files.map((file) => file.slice(0, 65_536).text());
      made = bundle(await Promise.all(read));
    } catch {
      made = { error: 'The files could not be read.' };
    }
    // The same files may be chosen again: only a change is told.
    if (input) input.value = '';
    if (files.length === 0) return;
    if ('error' in made) {
      error = made.error;
      changed = null;
    } else await set(made.pem);
  }
</script>

{#if certificate}
  <section class="card">
    <div class="label">Certificate</div>
    <p class="hint">
      What this page is encrypted with. The coordinator’s own makes every browser warn once; one of yours, from Let’s
      Encrypt or an authority your devices trust, does not.
    </p>

    {#if certificate.own}
      <dl transition:fold>
        <dt>In use</dt>
        <dd>Your own</dd>
        <dt>For</dt>
        <dd>{namesWords(certificate)}</dd>
        {#if certificate.until !== null}
          <dt>Until</dt>
          <dd>{day.format(certificate.until)}</dd>
        {/if}
      </dl>
    {:else}
      <dl transition:fold>
        <dt>In use</dt>
        <dd>The coordinator’s own, self-signed</dd>
      </dl>
    {/if}
    {#if certificate.fingerprint}
      <details>
        <summary>SHA-256 fingerprint</summary>
        <code>{fingerprintWords(certificate.fingerprint)}</code>
      </details>
    {/if}
    {#if trouble}
      <p class="note" transition:fold>{trouble.text}.</p>
    {/if}

    <input
      bind:this={input}
      type="file"
      accept=".pem,.crt,.cer,.key"
      multiple
      aria-label="Certificate and key files"
      hidden
      disabled={!live || busy}
      onchange={picked}
    />

    <div aria-live="polite">
      {#if changed}
        <div class="part" transition:fold>
          {#if changed === 'taken'}
            <p class="done" transition:fold>Your certificate is in use.</p>
            <p>
              Open this page again at a name it is for{#if certificate.own && opens}: <a href={opens}>{opens}</a>{/if}.
              At any other address the browser warns, and this tab may lose its connection.
            </p>
          {:else}
            <p class="done" transition:fold>The coordinator’s own certificate is in use again.</p>
            <p>Load this page again: the browser warns once more.</p>
          {/if}
        </div>
      {:else if confirming}
        <p transition:fold>
          Your certificate and its key are deleted from the coordinator. Browsers warn again until they are told to go
          on.
        </p>
      {/if}
      {#if error}
        <p class="failed" transition:fold role="alert">{error}</p>
      {/if}
    </div>

    <div class="buttons">
      {#if confirming}
        <button type="button" class="button" disabled={!live || busy} onclick={() => void set(null)}>
          Go back to the coordinator’s own
        </button>
        <button type="button" class="button" onclick={() => (confirming = false)}>Cancel</button>
      {:else}
        <button type="button" class="button" disabled={!live || busy} onclick={() => input?.click()}>
          {#if busy}
            <span class="spinner" aria-hidden="true"></span> The coordinator is changing it…
          {:else}
            {certificate.own ? 'Replace…' : 'Use your own…'}
          {/if}
        </button>
        {#if certificate.own}
          <button type="button" class="button" disabled={!live || busy} onclick={() => (confirming = true)}>
            Remove…
          </button>
        {/if}
      {/if}
    </div>
    <p class="hint">
      Choose the certificate with its chain and its private key together, as PEM files: with certbot, fullchain.pem and
      privkey.pem. The key must be ECDSA P-256, without a passphrase.
    </p>
  </section>
{/if}

<style>
  .card {
    max-width: 640px;
  }
  p:not(.hint) {
    margin: 12px 0 0;
    overflow-wrap: anywhere;
  }
  .buttons + .hint {
    margin: 12px 0 0;
  }
  dl {
    margin: 14px 0 0;
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 4px 16px;
  }
  dt {
    color: var(--muted);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  details {
    margin-top: 10px;
    font-size: 14px;
    color: var(--muted);
  }
  summary {
    cursor: pointer;
  }
  code {
    display: block;
    margin-top: 6px;
    font-size: 12px;
    overflow-wrap: anywhere;
  }
  a {
    text-decoration: underline;
  }
  .note {
    color: var(--wait);
  }
  .done {
    font-weight: 600;
    color: var(--ok);
  }
  .failed {
    color: var(--bad);
  }
  .buttons {
    margin-top: 16px;
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
  }
</style>
