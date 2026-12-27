<!-- The root's MQTT broker, in the settings (`lib/mqtt.ts`): how the link to it stands, its settings as a draft until
     saved (`lib/draft.ts`), and the owner's own root certificate, set at once. -->
<script lang="ts">
  import { type Command, type Outcome, outcomeWords } from '../lib/control.ts';
  import type { Drafts } from '../lib/drafts.ts';
  import type { Mqtt } from '../lib/messages.ts';
  import {
    DEFAULT_PREFIX,
    caCommand,
    certificate,
    defaultPort,
    mqttErrors,
    mqttStanding,
    mqttWhy,
    takenMqtt,
  } from '../lib/mqtt.ts';
  import DraftBar from './DraftBar.svelte';
  import Said from './Said.svelte';
  import { fold } from './moves.ts';

  let {
    mqtt,
    live,
    ask,
    drafts,
  }: {
    /** As the root tells it; `null` before it did. */
    mqtt: Mqtt | null;
    /** Whether the feed is open: nothing can be set while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
    /** The page's drafts, kept above the views. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const draft = drafts.mqtt();

  let standing = $derived(mqtt && mqttStanding(mqtt));
  let why = $derived(mqtt && mqttWhy(mqtt));
  let form = $derived($draft.shown);
  let errors = $derived(form && mqttErrors(form));
  let wrong = $derived(errors !== null && Object.values(errors).some((error) => error !== null));
  let locked = $derived(!live || $draft.saving);
  /** Whether the password is shown as it is typed. */
  let shown = $state(false);

  /** The certificate being sent, and why the last one was not taken. */
  let sending = $state(false);
  let refused = $state<string | null>(null);
  let input = $state<HTMLInputElement>();

  async function save() {
    shown = false;
    await draft.save();
    // The root never tells a password back: once it has the new one, there is none being edited.
    if ($draft.shown && !$draft.changed) draft.feed({ ...$draft.shown, password: null });
  }

  function discard() {
    shown = false;
    draft.discard();
  }

  async function sendCa(der: Uint8Array | null) {
    sending = true;
    const outcome = await ask(caCommand(der));
    sending = false;
    refused = outcome.kind === 'done' ? null : outcomeWords(outcome);
  }

  async function picked() {
    const file = input?.files?.[0];
    if (!file) return;
    refused = null;
    let read: ReturnType<typeof certificate>;
    try {
      // No certificate is near as large: a file picked by mistake is not read whole.
      read = certificate(new Uint8Array(await file.slice(0, 65_536).arrayBuffer()));
    } catch {
      read = { error: 'The file could not be read.' };
    }
    // The same file may be chosen again: only a change is told.
    if (input) input.value = '';
    if ('error' in read) refused = read.error;
    else await sendCa(read.der);
  }
</script>

{#snippet field(name: string, key: 'host' | 'port' | 'user' | 'prefix', placeholder: string)}
  <label class="setting">
    <span>{name}</span>
    <input
      class="input"
      type="text"
      inputmode={key === 'port' ? 'numeric' : 'text'}
      {placeholder}
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
      data-1p-ignore
      data-lpignore="true"
      aria-invalid={errors?.[key] !== null}
      disabled={locked}
      value={form?.[key]}
      oninput={(event) => {
        draft.edit({ [key]: event.currentTarget.value });
      }}
    />
  </label>
  {#if errors?.[key]}
    <p class="wrong" transition:fold>{errors[key]}</p>
  {/if}
{/snippet}

{#if mqtt && form && standing}
  <section class="card">
    <div class="card-top">
      <div>
        <div class="label">MQTT</div>
        <p class="hint">Shows and controls the rooms in Home Assistant, for one. The heating does not need it.</p>
      </div>
      <Said sign={$draft.said} />
    </div>

    <div class="standing" role="status">
      <span class="dot {standing.dot}" aria-hidden="true"></span>
      <strong>{standing.words}</strong>
    </div>
    {#if why}
      <p class="hint why" transition:fold>{why}</p>
    {/if}

    {@render field('Broker', 'host', 'None: MQTT is off')}

    <!-- With no broker the rest says nothing, but what cannot be saved is not hidden. -->
    {#if form.host.trim() !== '' || wrong}
      <div class="part" transition:fold>
        {@render field('Port', 'port', String(defaultPort(form.tls)))}

        <label class="setting">
          <span>Encrypted (TLS)</span>
          <input
            type="checkbox"
            role="switch"
            checked={form.tls}
            disabled={locked}
            onchange={(event) => {
              draft.edit({ tls: event.currentTarget.checked });
            }}
          />
        </label>
        {#if form.tls}
          <div class="part" transition:fold>
            <label class="setting">
              <span>Check the broker’s certificate</span>
              <input
                type="checkbox"
                role="switch"
                checked={form.check}
                disabled={locked}
                onchange={(event) => {
                  draft.edit({ check: event.currentTarget.checked });
                }}
              />
            </label>
            {#if form.check}
              <div class="setting" transition:fold>
                <span>
                  Your own root certificate
                  <span class="hint">
                    {mqtt.ca ? 'Trusted beside Let’s Encrypt’s.' : 'None: only Let’s Encrypt’s is trusted.'}
                  </span>
                </span>
                <span class="buttons">
                  <input
                    bind:this={input}
                    type="file"
                    accept=".pem,.crt,.cer,.der"
                    aria-label="Root certificate file"
                    hidden
                    onchange={picked}
                  />
                  <button type="button" class="button" disabled={!live || sending} onclick={() => input?.click()}>
                    {mqtt.ca ? 'Replace…' : 'Choose a file…'}
                  </button>
                  {#if mqtt.ca}
                    <button type="button" class="button" disabled={!live || sending} onclick={() => sendCa(null)}>
                      Remove
                    </button>
                  {/if}
                </span>
              </div>
              {#if refused}
                <p class="failed" transition:fold role="alert">{refused}</p>
              {/if}
            {:else}
              <p class="wrong" transition:fold>
                The connection is encrypted, but a server that pretends to be the broker is not told apart, and gets the
                password.
              </p>
            {/if}
          </div>
        {:else}
          <p class="hint" transition:fold>
            Without it, the password and the rooms’ readings cross your network in the clear.
          </p>
        {/if}

        <label class="setting">
          <span>
            Take commands
            <span class="hint">
              {form.commands
                ? 'Home Assistant, or anyone the broker lets publish, can set the rooms.'
                : 'Only shows the rooms: they are set here and at the wall.'}
            </span>
          </span>
          <input
            type="checkbox"
            role="switch"
            checked={form.commands}
            disabled={locked}
            onchange={(event) => {
              draft.edit({ commands: event.currentTarget.checked });
            }}
          />
        </label>

        {@render field('User', 'user', 'None')}

        <!-- Hidden by its style, not its type: a password manager would take a password field for the page's own. -->
        <div class="setting">
          <span id="mqtt-password">Password</span>
          {#if form.password === null}
            <span class="buttons">
              {#if !mqtt.password}<span class="value">None</span>{/if}
              <button
                type="button"
                class="button"
                disabled={locked}
                onclick={() => {
                  draft.edit({ password: '' });
                }}
              >
                {mqtt.password ? 'Change…' : 'Set…'}
              </button>
            </span>
          {:else}
            <!-- svelte-ignore a11y_autofocus -->
            <input
              class={['input', { dotted: !shown }]}
              type="text"
              placeholder="None"
              autofocus
              autocomplete="off"
              autocapitalize="off"
              spellcheck="false"
              data-1p-ignore
              data-lpignore="true"
              aria-labelledby="mqtt-password"
              aria-invalid={errors?.password !== null}
              disabled={locked}
              value={form.password}
              oninput={(event) => {
                draft.edit({ password: event.currentTarget.value });
              }}
            />
          {/if}
        </div>
        {#if form.password !== null}
          <div class="part" transition:fold>
            {#if errors?.password}
              <p class="wrong" transition:fold>{errors.password}</p>
            {:else if form.password === '' && mqtt.password}
              <p class="hint" transition:fold>Left empty, the password set now is taken out.</p>
            {/if}
            <label class="setting">
              <span>Show password</span>
              <input type="checkbox" bind:checked={shown} />
            </label>
          </div>
        {/if}

        {@render field('Topics start with', 'prefix', DEFAULT_PREFIX)}
        {#if takenMqtt(form).prefix !== mqtt.prefix}
          <p class="hint" transition:fold>
            Home Assistant takes the rooms under another name for new devices, and keeps the old ones until you remove
            them.
          </p>
        {/if}
      </div>
    {/if}

    {#if $draft.changed}
      <DraftBar
        what="These settings were"
        overtaken={$draft.overtaken}
        error={$draft.error}
        saving={$draft.saving}
        locked={locked || wrong}
        ondiscard={discard}
        onsave={save}
      />
    {/if}
  </section>
{/if}

<style>
  .card {
    max-width: 640px;
  }
  .standing {
    margin-top: 14px;
    display: flex;
    align-items: center;
    gap: 9px;
  }
  .why {
    margin: 6px 0 8px;
  }
  .setting .hint {
    display: block;
  }
  /* The labels give way in a narrow card, not the fields. */
  .setting > .input,
  .buttons {
    flex: none;
  }
  /* What unfolds goes on under the row before it, as a row does. */
  .setting + div > :global(.setting:first-child) {
    border-top: 1px solid var(--line);
  }
  .buttons {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    flex-wrap: wrap;
    gap: 8px;
  }
  .value {
    margin-right: 4px;
  }
  .dotted {
    -webkit-text-security: disc;
  }
  .wrong {
    margin: 0 0 8px;
    font-size: 13px;
    color: var(--wait);
  }
  .failed {
    margin: 0 0 8px;
    font-size: 14px;
    color: var(--bad);
  }
</style>
