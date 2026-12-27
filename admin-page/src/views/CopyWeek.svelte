<!-- A room's week copied to other rooms (`lib/weekcopy.ts`), under its editor: the rooms chosen, whose temperatures
     its levels have there, and what each room would get, shown before anything is sent. -->
<script lang="ts">
  import type { Command, Outcome } from '../lib/control.ts';
  import { arrival } from '../lib/drafts.ts';
  import { degrees, zoneName } from '../lib/format.ts';
  import type { Zone } from '../lib/messages.ts';
  import { followed } from '../lib/shared.ts';
  import type { House } from '../lib/tree.ts';
  import { type Week, levelColour, levelValue, levelsInUse, sameWeek, weekCommand } from '../lib/week.ts';
  import { type Copy, type Temperatures, WeekCopy, copyOf, copyTargets, hasPeriods } from '../lib/weekcopy.ts';
  import Said from './Said.svelte';
  import { fold } from './moves.ts';

  let {
    zone,
    week,
    unsaved,
    house,
    live,
    ask,
  }: {
    /** The room the week is of. */
    zone: Zone;
    /** Its week as the root holds it: what is copied. */
    week: Week;
    /** Whether that week is being changed here, unsaved. */
    unsaved: boolean;
    house: House;
    /** Whether the feed is open: nothing can be asked while it is not. */
    live: boolean;
    /** Ask the root for a command. */
    ask: (command: Command) => Promise<Outcome>;
  } = $props();

  const copies = new WeekCopy({
    read: (zone) => ask({ type: 'read_week', zone }),
    write: (zone, week) => ask(weekCommand(zone, week)),
  });

  const TEMPERATURES: readonly { which: Temperatures; name: string; about: string }[] = [
    {
      which: 'own',
      name: 'Each room’s own',
      about:
        'A room keeps the temperature it has for a level, where that is cooler or warmer than normal as it is here. Any other is as far from the room’s normal temperature as here.',
    },
    {
      which: 'same',
      name: 'Same as here',
      about: 'The levels are as warm as here, whatever a room’s normal temperature.',
    },
  ];

  let open = $state(false);
  let temperatures = $state<Temperatures>('own');

  let targets = $derived(copyTargets(house, zone.zone));
  /** The rooms chosen, which the button sends to: what is done is chosen no more. */
  let chosen = $derived(targets.filter((room) => isChosen($copies.get(room.zone))));
  let copying = $derived([...$copies.values()].some(({ step }) => step === 'copying'));
  let reading = $derived(chosen.some((room) => $copies.get(room.zone)?.step === 'reading'));
  let locked = $derived(!live || copying || unsaved);

  function isChosen(copy: Copy | undefined): boolean {
    return copy !== undefined && copy.step !== 'done';
  }

  function toggle(room: Zone) {
    if (isChosen($copies.get(room.zone))) copies.leave(room.zone);
    else void copies.choose(room.zone);
  }

  /** Choose every room, or, where all are, none. */
  function toggleAll() {
    if (chosen.length === targets.length) {
      copies.clear();
      return;
    }
    for (const room of targets) if (!isChosen($copies.get(room.zone))) void copies.choose(room.zone);
  }

  /** What `room` would get, by its week as read: its levels' temperatures, and what to know of it; `null` while that
   * is not known. */
  function planned(room: Zone, copy: Copy | undefined) {
    if (!isChosen(copy) || !copy?.own) return null;
    const after = copyOf(week, zone.normal, copy.own, temperatures, room);
    const levels = levelsInUse(after).map((level) => ({ level, value: levelValue(after, level) }));
    if (sameWeek(after, copy.own)) return { levels, note: 'It has this week already.' };
    const at = followed(house.weeks, room.zone);
    const follows = at === null ? null : (house.weeks?.[at] ?? null);
    if (follows) return { levels, note: `It follows “${follows.name}” no more.` };
    return { levels, note: hasPeriods(copy.own) ? 'Replaces the week it has.' : null };
  }

  let rows = $derived(
    targets.map((room) => {
      const copy = $copies.get(room.zone);
      // Said of the week as it is now: once that is changed, the room no longer has it.
      const has = copy?.step === 'done' && copy.of !== null && sameWeek(copy.of, week);
      return { room, copy, plan: planned(room, copy), sign: has ? arrival(house, room.zone, true) : null };
    }),
  );
</script>

{#if targets.length > 0}
  <div class="copies">
    <button
      type="button"
      class="button"
      aria-expanded={open}
      disabled={copying || (!open && locked)}
      onclick={() => {
        open = !open;
        copies.clear();
      }}
    >
      {open ? 'Done' : 'Copy to other rooms…'}
    </button>
    {#if open}
      <div class="form" transition:fold>
        <p class="hint">
          The rooms chosen get this week in place of their own. Each keeps its normal temperature, and each week can
          then be changed by itself.
        </p>
        <div class="which" role="group" aria-label="The levels’ temperatures">
          <span class="hint">Temperatures</span>
          {#each TEMPERATURES as { which, name } (which)}
            <button
              type="button"
              class={{ button: true, on: temperatures === which }}
              aria-pressed={temperatures === which}
              disabled={locked}
              onclick={() => {
                temperatures = which;
              }}
            >
              {name}
            </button>
          {/each}
        </div>
        <p class="hint">{TEMPERATURES.find(({ which }) => which === temperatures)?.about}</p>
        <ul>
          {#each rows as { room, copy, plan, sign } (room.zone)}
            <li>
              <label>
                <input
                  type="checkbox"
                  checked={isChosen(copy)}
                  disabled={locked}
                  onchange={() => {
                    toggle(room);
                  }}
                />
                {zoneName(room)}
              </label>
              <span class="fares">
                {#if copy?.step === 'reading' || copy?.step === 'copying'}
                  <span class="spinner" aria-hidden="true"></span>
                {/if}
                <Said plain {sign} there="Copied" />
              </span>
              {#if plan}
                <div class="plan figures" transition:fold>
                  <span>Normal {degrees(room.normal)}</span>
                  {#each plan.levels as { level, value } (level)}
                    <span>
                      <span class="swatch still" style:--level={levelColour(level)} aria-hidden="true"></span>
                      {degrees(value)}
                    </span>
                  {/each}
                  {#if plan.note}<span class="note">{plan.note}</span>{/if}
                </div>
              {/if}
              {#if copy?.error}<p class="failed" role="alert" transition:fold>{copy.error}</p>{/if}
            </li>
          {/each}
        </ul>
        {#if unsaved}
          <p class="hint" transition:fold>Save or discard the changes to this week first.</p>
        {/if}
        <div class="buttons">
          {#if targets.length > 1}
            <button type="button" class="button" disabled={locked} onclick={toggleAll}>
              {chosen.length === targets.length ? 'None' : 'All'}
            </button>
          {/if}
          <button
            type="button"
            class="button primary"
            disabled={locked || reading || chosen.length === 0}
            onclick={() => void copies.copy(week, zone.normal, temperatures, targets)}
          >
            {#if copying}
              <span class="spinner" aria-hidden="true"></span> Copying…
            {:else if chosen.length === 0}
              Copy
            {:else}
              Copy to {chosen.length === 1 ? '1 room' : `${chosen.length} rooms`}
            {/if}
          </button>
        </div>
      </div>
    {/if}
  </div>
{/if}

<style>
  .copies {
    margin-top: 16px;
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding-top: 10px;
  }
  .form .hint {
    margin: 0;
  }
  .which,
  .buttons {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
  }
  .which .hint {
    margin-right: 4px;
  }
  .on {
    color: var(--warm);
    border-color: var(--warm);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: 4px 0;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0 12px;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  label {
    min-height: 36px;
    display: flex;
    align-items: center;
    gap: 10px;
    cursor: pointer;
  }
  label:has(:disabled) {
    cursor: default;
  }
  [type='checkbox'] {
    width: 18px;
    height: 18px;
    margin: 0;
    accent-color: var(--warm);
  }
  .fares {
    margin-left: auto;
  }
  .plan,
  .failed {
    flex-basis: 100%;
  }
  .plan {
    padding: 0 0 6px 28px;
    display: flex;
    flex-wrap: wrap;
    gap: 4px 14px;
    font-size: 13px;
    color: var(--muted);
  }
  .plan > span {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .failed {
    margin: 0;
    padding: 0 0 6px 28px;
    font-size: 13px;
    color: var(--bad);
  }
</style>
