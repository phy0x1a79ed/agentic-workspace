<script lang="ts">
  import { problem } from '../lib/api';
  import { ago } from '../lib/format';
  import { app } from '../lib/state.svelte';
  import type { SeatRow } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import { groups, labelOf, PLACES, type Seated } from './seats';

  let { shown }: { shown: boolean } = $props();
  const HOLD_MS = 500;
  const list = $derived(groups(app.seats, app.secretary, app.asking));
  const label = (s: Seated) => labelOf(s.row, app.secretary, s.place);

  $effect(() => { if (shown) void app.loadSeats(); });

  /** A long press renames the seat, and the click it ends opens nothing. */
  let hold: ReturnType<typeof setTimeout> | undefined;
  let pressed = false;
  function press(s: Seated) {
    pressed = false;
    clearTimeout(hold);
    hold = setTimeout(() => { pressed = true; void rename(s); }, HOLD_MS);
  }
  const lift = () => clearTimeout(hold);
  async function rename(s: Seated) {
    const now = label(s), title = prompt('Name this seat', now)?.trim();
    if (!title || title === now) return;
    try { await app.api.renameSeat(s.row.name, title); void app.loadSeats(); } catch (e) { app.toast(`Not renamed: ${problem(e)}`); }
  }
  function open(r: SeatRow) {
    if (pressed) pressed = false;
    else app.openSeat(r.name);
  }
</script>

<h3>Seats</h3>
<p class="note">A seat is a lasting agent bound to a chat. It wakes on a message, sleeps after 4 h idle, and keeps its conversation.</p>
{#if !list.length}<p class="note">{app.seatsError ? `The seats did not load: ${app.seatsError}` : 'No seats'}</p>{/if}
{#each list as g (g.place)}
  <h4 class="grp">{#if g.place === 'secretary'}Secretary{:else}<em class="pf" style:color={PLACES[g.place].color}><Icon name={PLACES[g.place].icon} /></em>{PLACES[g.place].name}{/if}</h4>
  {#each g.seats as seated (seated.row.name)}
    {@const { row, status } = seated}
    {@const place = PLACES[seated.place]}
    <button class="seat" data-st={status} onclick={() => open(row)} onpointerdown={() => press(seated)} onpointerup={lift} onpointerleave={lift} onpointercancel={lift} oncontextmenu={(e) => e.preventDefault()}>
      <i class="sd" role="img" aria-label={status}></i>
      <span>
        <b>{#if g.place === 'secretary' || g.place === 'room'}<em class="pf" style:color={place.color} role="img" aria-label={place.one}><Icon name={place.icon} /></em>{/if}{label(seated)}</b>
        <small>{row.node}{row.last_line ? ` · ${ago(row.last_line.at * 1000)}` : ''}</small>
        {#if row.last_line}<small class="last">{row.last_line.text}</small>{/if}
      </span>
    </button>
  {/each}
{/each}
