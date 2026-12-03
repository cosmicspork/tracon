<script lang="ts">
  // Every schedule, grouped by the node that keeps it, since that node runs
  // it. A peer's are shown as it last reported them; while it is out of
  // reach they are dimmed and cannot be changed, and say why.
  import { onMount } from 'svelte'
  import LaneHeader from '../components/LaneHeader.svelte'
  import ScheduleEditor from '../components/ScheduleEditor.svelte'
  import ScheduleRow from '../components/ScheduleRow.svelte'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { byNode } from '../lib/schedules'
  import { store } from '../lib/store.svelte'
  import type { Schedule } from '../lib/types'

  let editing = $state<Schedule | 'new' | null>(null)
  const groups = $derived(byNode(store.schedules))

  onMount(() => void store.refreshSchedules())

  function hint(g: (typeof groups)[number]): string {
    if (g.unreachable)
      return `unreachable${g.reported_ms ? ` · reported ${formatAge(g.reported_ms, clock.now)} ago` : ''} · shown as last reported`
    return g.here ? `kept here · runs while this node is up` : `kept on ${g.name} · runs while it is up`
  }
</script>

<div class="h4">
  Schedules
  <b>{store.schedules.length} across {groups.length} {groups.length === 1 ? 'node' : 'nodes'}</b>
</div>

{#if editing}
  <ScheduleEditor schedule={editing === 'new' ? null : editing} ondone={() => (editing = null)} />
{:else}
  <div class="bar"><button class="btn p" onclick={() => (editing = 'new')}>New schedule</button></div>
{/if}

{#if !store.schedules.length && !editing}
  <p class="empty">
    No schedules yet. A schedule starts a session later or on a repeat, on the node that keeps it, whether or not this
    browser is open. Make one here, with "when" in the composer, or with <code>tracon schedule add</code>.
  </p>
{/if}

{#each groups as g (g.node_id)}
  <section>
    <LaneHeader heading={g.name} count={g.schedules.length} hint={hint(g)} />
    <div class="rows">
      {#each g.schedules as s (s.id)}
        <ScheduleRow schedule={s} onedit={(x) => (editing = x)} />
      {/each}
    </div>
  </section>
{/each}

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-width: 0;
  }
  .rows {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .bar {
    display: flex;
  }
  .empty {
    color: var(--ink2);
    font: 13px/1.5 var(--sans);
    max-width: 60ch;
  }
</style>
