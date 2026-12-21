<!-- A coordinator's actuator channels (§6.2): for each its zone, whether its loop is open and why, and its
     actuators' type and whether they are fed (`lib/channels.ts`). -->
<script lang="ts">
  import { channelWords, openWords } from '../lib/channels.ts';
  import { zoneName } from '../lib/format.ts';
  import type { Channel, Zone } from '../lib/messages.ts';
  import { href } from '../lib/route.ts';
  import { fold } from './moves.ts';

  let {
    channels,
    zones,
    stale,
  }: {
    channels: readonly Channel[];
    zones: ReadonlyMap<number, Zone>;
    /** Whether the coordinator is silent: they are then as it last told them. */
    stale: boolean;
  } = $props();

  let rows = $derived(
    channels.map((channel, number) => {
      const zone = channel.zone === null ? undefined : zones.get(channel.zone);
      const name = channel.zone === null ? null : zone ? zoneName(zone) : `Zone ${channel.zone + 1}`;
      return { number, zone, name, words: channelWords(channel, zone) };
    }),
  );
  let summary = $derived(openWords(channels));
</script>

<section class="card channels">
  <div class="heading">
    <div class="label">Actuator channels</div>
    {#if summary}<span class="sub figures">{summary}</span>{/if}
  </div>
  {#if stale}
    <p class="sub" transition:fold>As it last told them: it does not answer.</p>
  {/if}
  <ul class="rows">
    {#each rows as { number, zone, name, words } (number)}
      <li>
        <svelte:element
          this={zone ? 'a' : 'div'}
          class={{ 'row-link': true, plain: !zone, unused: words.flow === 'unused' }}
          href={zone ? href({ view: 'room', zone: zone.zone }) : undefined}
        >
          <span class="number figures" aria-label="Channel {number + 1}">{number + 1}</span>
          <span class="what">
            <span class="name">{name ?? words.valve}</span>
            {#if words.why}<span class="sub">{words.why}</span>{/if}
            <span class="sub">{words.feed}</span>
          </span>
          {#if name !== null}<span class="valve {words.flow}">{words.valve}</span>{/if}
          {#if zone}<span class="chevron" aria-hidden="true">›</span>{/if}
        </svelte:element>
      </li>
    {:else}
      <li><p class="empty">This board has none.</p></li>
    {/each}
  </ul>
</section>

<style>
  .channels {
    grid-column: 1 / -1;
  }
  .heading {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 6px;
  }
  .rows {
    margin-bottom: -10px;
  }
  .plain:hover {
    background: none;
  }
  .number {
    flex: none;
    width: 26px;
    height: 26px;
    display: grid;
    place-items: center;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--muted);
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 50%;
  }
  .unused .name {
    font-weight: 400;
    color: var(--faint);
  }
  .valve {
    flex: none;
    font-weight: 600;
    color: var(--muted);
    transition: color var(--slow) var(--ease);
  }
  .valve.open {
    color: var(--warm);
  }
  .valve.kept {
    color: var(--cool);
  }
</style>
