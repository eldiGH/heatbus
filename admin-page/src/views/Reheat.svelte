<!-- Under a change of a room that is being given an end: that its floor takes hours to warm it again, where the change
     is long and colder than what the room's week has at that end (`lib/hold.ts`, `reheatWords`). -->
<script lang="ts">
  import type { Drafts } from '../lib/drafts.ts';
  import { type Until, reheatWords } from '../lib/hold.ts';
  import type { Zone } from '../lib/messages.ts';
  import { valueAt } from '../lib/week.ts';
  import { fold } from './moves.ts';

  let {
    zone,
    end,
    value,
    normal,
    drafts,
  }: {
    zone: Zone;
    /** The end chosen, and the temperature until then, °C. */
    end: Until | null;
    value: number;
    /** The room's normal temperature once it ends, °C. */
    normal: number;
    /** The page's drafts: the room's week as the root holds it is read for its editor. */
    drafts: Drafts;
  } = $props();

  // svelte-ignore state_referenced_locally
  const editor = drafts.week(zone.zone);

  /** What the room heats to once it ends: by its week, or its normal temperature while that is not read. */
  let then = $derived.by(() => {
    const { saved } = $editor;
    const value = saved && end?.kind === 'ok' ? valueAt(saved, normal, end.at) : normal;
    return Math.min(zone.max, Math.max(zone.min, value));
  });
  let words = $derived(reheatWords(end, value, then));
</script>

{#if words}<p class="hint" role="status" transition:fold>{words}</p>{/if}
