<!-- The page's sections, as its navigation: along the top, or along the bottom of a narrow screen (`Shell.svelte`). What
     marks the one shown glides to the next. -->
<script lang="ts">
  import { SECTIONS, type Section, href } from '../lib/route.ts';
  import Icon from './Icon.svelte';
  import { appear } from './moves.ts';

  let { section, alarms }: { section: Section; alarms: Partial<Record<Section, string | null>> } = $props();

  const NAMES: Record<Section, string> = {
    rooms: 'Rooms',
    devices: 'Devices',
    updates: 'Updates',
    settings: 'Settings',
  };

  const links = $state<Partial<Record<Section, HTMLElement>>>({});
  /** The navigation's width: the links lie anew as it changes, with the window or as the font comes. */
  let width = $state(0);
  let mark = $derived.by(() => {
    const link = links[section];
    return width > 0 && link ? { left: link.offsetLeft, width: link.offsetWidth } : null;
  });
</script>

<div class="tabs" bind:clientWidth={width}>
  {#if mark}
    <span class="mark" style:translate="{mark.left}px" style:width="{mark.width}px"></span>
  {/if}
  {#each SECTIONS as name (name)}
    <a bind:this={links[name]} href={href({ view: name })} aria-current={section === name ? 'page' : undefined}>
      <span class="icon">
        <Icon {name} />
        {#if alarms[name]}
          <span class="dot {alarms[name]}" transition:appear></span>
        {/if}
      </span>
      {NAMES[name]}
    </a>
  {/each}
</div>

<style>
  .tabs {
    position: relative;
    display: flex;
    gap: 4px;
  }
  .mark {
    position: absolute;
    inset: 0 auto 0 0;
    background: var(--surface);
    border-radius: 999px;
    box-shadow: 0 0 0 1px var(--line);
    transition:
      translate var(--move) var(--ease),
      width var(--move) var(--ease);
  }
  a {
    position: relative;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 12px;
    font-size: 14px;
    font-weight: 550;
    color: var(--muted);
    border-radius: 999px;
    transition: color var(--quick) var(--ease);
  }
  a:hover,
  a[aria-current] {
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
  @media (width < 720px) {
    .tabs {
      display: grid;
      grid-template-columns: repeat(4, 1fr);
    }
    .mark {
      /* Along with the page, which slides under it here (`app.css`). */
      transition-duration: var(--travel);
      transition-timing-function: var(--travel-ease);
      background: color-mix(in srgb, var(--warm) 11%, transparent);
      border-radius: 12px;
      box-shadow: none;
    }
    a {
      flex-direction: column;
      gap: 3px;
      padding: 6px 0 4px;
      font-size: 11.5px;
      border-radius: 12px;
    }
    a[aria-current] {
      color: var(--warm);
    }
  }
</style>
