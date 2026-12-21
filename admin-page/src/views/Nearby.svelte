<!-- The Wi-Fi networks the root hears, to pick one from (`lib/nearby.ts`): the strongest first, each with its signal. -->
<script lang="ts">
  import { type Nearby, bars, signalWords } from '../lib/nearby.ts';

  let {
    found,
    chosen,
    current,
    disabled,
    onpick,
  }: {
    found: readonly Nearby[];
    /** The name in the form now. */
    chosen: string;
    /** The network the root is on. */
    current: string | null;
    disabled: boolean;
    onpick: (network: Nearby) => void;
  } = $props();
</script>

<ul aria-label="Networks nearby">
  {#each found as network (network.ssid)}
    <li>
      <button
        type="button"
        aria-pressed={network.ssid === chosen}
        {disabled}
        onclick={() => {
          onpick(network);
        }}
      >
        <svg viewBox="0 0 20 16" width="20" height="16" aria-hidden="true">
          {#each [1, 2, 3, 4] as bar (bar)}
            <rect
              x={(bar - 1) * 5}
              y={16 - bar * 4}
              width="3.5"
              height={bar * 4}
              rx="1"
              class={{ lit: bar <= bars(network.rssi) }}
            />
          {/each}
        </svg>
        <span class="name">{network.ssid}</span>
        <span class="about">
          {#if network.ssid === current}now ·{/if}
          {#if network.open}no password ·{/if}
          {signalWords(network.rssi)}, <span class="figures">{network.rssi} dBm</span>
        </span>
      </button>
    </li>
  {/each}
</ul>

<style>
  ul {
    margin: 8px 0;
    padding: 0;
    list-style: none;
    max-height: 290px;
    overflow-y: auto;
    border: 1px solid var(--line);
    border-radius: 12px;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  button {
    width: 100%;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 12px;
    padding: 11px 14px;
    background: none;
    border: 0;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  button:hover:not(:disabled),
  button[aria-pressed='true'] {
    background: var(--surface-2);
  }
  button[aria-pressed='true'] .name {
    font-weight: 600;
  }
  svg {
    flex: none;
    fill: var(--line);
  }
  .lit {
    fill: currentColor;
  }
  .name {
    flex: 1 1 120px;
    overflow-wrap: anywhere;
  }
  .about {
    color: var(--muted);
    font-size: 13px;
  }
</style>
