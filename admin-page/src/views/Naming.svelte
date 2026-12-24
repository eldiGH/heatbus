<!-- What a coordinator is called (`lib/board.ts`): typed, and saved by its button. The root keeps the name for that
     place in the tree, so it is saved also while the board there is silent. -->
<script lang="ts">
  import { boardName, nameTold, naming } from '../lib/board.ts';
  import { type Command, type Outcome, outcomeWords } from '../lib/control.ts';
  import type { Device } from '../lib/messages.ts';
  import { fold } from './moves.ts';

  let {
    device,
    live,
    ask,
  }: {
    device: Device;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  /** What was typed; `null` while the field shows the name the root tells. */
  let typed = $state<string | null>(null);
  /** The name last saved, until the root tells it. */
  let saved = $state<string | null>(null);
  let saving = $state(false);
  let failed = $state<string | null>(null);

  let shown = $derived(typed ?? device.name ?? '');
  let check = $derived(naming(device.name, shown));

  // Once the root tells what was saved, the field follows the root again; not before, and not while one types.
  $effect(() => {
    if (nameTold(saved, device.name)) [typed, saved] = [null, null];
  });

  async function save() {
    saving = true;
    failed = null;
    const name = shown.trim();
    const outcome = await ask(boardName(device.path, name));
    saving = false;
    if (outcome.kind === 'done') saved = name;
    else failed = outcomeWords(outcome);
  }
</script>

<form
  class="setting"
  onsubmit={(event) => {
    event.preventDefault();
    void save();
  }}
>
  <label for="naming">Name</label>
  <span class="field">
    <input
      id="naming"
      class="input"
      type="text"
      autocomplete="off"
      data-1p-ignore
      data-lpignore="true"
      placeholder={device.path === 'root' ? 'Root coordinator' : 'Coordinator'}
      aria-invalid={check.fault !== null}
      disabled={saving}
      value={shown}
      oninput={(event) => {
        typed = event.currentTarget.value;
        saved = null;
        failed = null;
      }}
    />
    {#if check.changed}
      <button type="submit" class="button primary" disabled={!live || saving || check.fault !== null} transition:fold>
        {saving ? 'Saving…' : 'Save'}
      </button>
    {/if}
  </span>
</form>
{#if check.fault ?? failed}
  <p class="wrong" transition:fold role="alert">{check.fault ?? failed}</p>
{/if}

<style>
  .setting {
    margin-bottom: 10px;
    border-bottom: 1px solid var(--line);
  }
  .field {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    flex: 1;
  }
  .field .input {
    width: 100%;
    max-width: 260px;
  }
  .wrong {
    margin: 0 0 10px;
    font-size: 13px;
    color: var(--wait);
  }
</style>
