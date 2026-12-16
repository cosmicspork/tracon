<script lang="ts">
  // One schedule: when it fires next, its rule and what it starts, its last
  // runs as chips linking to their sessions, and what can be done with it.
  // A peer's that cannot be reached is shown as last reported, dimmed, with
  // its actions off and why beside them.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { goingRun, runChip, scheduleMeta, untilLabel } from '../lib/schedules'
  import { store } from '../lib/store.svelte'
  import type { Schedule } from '../lib/types'

  let {
    schedule,
    runs = true,
    onedit = null,
  }: { schedule: Schedule; runs?: boolean; onedit?: ((s: Schedule) => void) | null } = $props()

  const going = $derived(goingRun(schedule))
  const off = $derived(schedule.unreachable ?? null)
  const tone = $derived(off ? 'dim' : schedule.paused ? 'wait' : going ? 'run' : 'none')
  const age = $derived(
    schedule.paused
      ? 'paused'
      : off && schedule.next_due_ms !== null && schedule.next_due_ms < clock.now
        ? 'missed'
        : going
          ? 'now'
          : schedule.next_due_ms !== null
            ? untilLabel(schedule.next_due_ms, clock.now)
            : '—',
  )
  const status = $derived(
    schedule.paused ? 'Paused' : off ? 'Held' : going ? (going.outcome === 'starting' ? 'Starting' : 'Running') : '',
  )
  let busy = $state(false)
  let error = $state<string | null>(null)

  async function act(what: 'run' | 'pause' | 'resume') {
    busy = true
    error = null
    try {
      if (what === 'run') await api.runSchedule(schedule.id)
      else if (what === 'pause') await api.pauseSchedule(schedule.id)
      else await api.resumeSchedule(schedule.id)
      await store.refreshSchedules()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

<div class="line qrow gutter tone-{tone}" class:off>
  <span class="age" title={schedule.next_due_ms ? `next ${new Date(schedule.next_due_ms).toLocaleString()}` : ''}
    >{age}</span
  >
  <span class="gi" aria-hidden="true">{schedule.paused ? ICON.warning : off ? ICON.warning : ICON.duration}</span>
  <span class="body">
    <span class="ti">{#if status}<em>{status}</em>{/if}{schedule.name}</span>
    <span class="qrow-meta">
      {#if schedule.here === false}<span class="chip">{schedule.node_name ?? 'peer'}</span>{/if}
      {#each scheduleMeta(schedule) as m, i (i)}<span>{#if m.code}<code>{m.text}</code>{:else}{m.text}{/if}</span>{/each}
      {#if schedule.paused?.reason}<span class="why">{schedule.paused.reason}</span>{/if}
      {#if going?.session_id}<span>the {going.manual ? 'run by hand' : 'last run'} is still going{schedule.overlap === 'skip' ? '; the next is skipped if it has not ended' : ''}</span>{/if}
      {#if off && schedule.reported_ms}<span>reported {formatAge(schedule.reported_ms, clock.now)} ago</span>{/if}
    </span>
    {#if runs && schedule.runs.length}
      <span class="qrow-meta runs">
        {#each schedule.runs as r (r.id)}
          {@const c = runChip(r, clock.now)}
          {#if r.session_id}
            <a class="chip solid {c.tone}" href="/sessions/{r.session_id}" title={c.title}>{c.text}</a>
          {:else}
            <span class="chip solid {c.tone}" title={c.title}>{c.text}</span>
          {/if}
        {/each}
      </span>
    {/if}
    {#if error}<span class="fail">{error}</span>{/if}
  </span>
  <span class="side">
    {#if going?.session_id}<a class="lnk" href="/sessions/{going.session_id}">Open the run</a>{/if}
    <button class="lnk" disabled={busy || !!off} onclick={() => act('run')}>Run now</button>
    {#if schedule.paused}
      <button class="lnk" disabled={busy || !!off} onclick={() => act('resume')}>Resume</button>
    {:else}
      <button class="lnk" disabled={busy || !!off} onclick={() => act('pause')}>Pause</button>
    {/if}
    {#if onedit}<button class="lnk" disabled={busy || !!off} onclick={() => onedit(schedule)}>Edit</button>{/if}
    {#if off}<span class="note">needs {schedule.node_name ?? 'its node'}</span>{/if}
  </span>
</div>

<style>
  .line {
    display: grid;
    grid-template-columns: 52px 22px minmax(0, 1fr) auto;
    column-gap: 10px;
    align-items: start;
    padding: 10px 0 10px 14px;
  }
  .age {
    font: 12px var(--mono);
    color: var(--dim);
    padding-top: 2px;
    white-space: nowrap;
  }
  .gi {
    font: 14px/20px var(--mono);
    text-align: center;
  }
  .tone-wait .gi,
  .tone-wait .ti em {
    color: var(--wait);
  }
  .tone-run .gi,
  .tone-run .ti em {
    color: var(--acc);
  }
  .tone-dim .gi {
    color: var(--dim);
  }
  .off .body {
    opacity: 0.62;
  }
  .body {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .ti em {
    margin-right: 8px;
  }
  .runs a {
    text-decoration: none;
  }
  .why,
  .note {
    color: var(--ink2);
  }
  .note {
    font: 11.5px var(--mono);
  }
  .fail {
    color: var(--crit);
    font: 12px var(--mono);
  }
  .side {
    display: flex;
    gap: 12px;
    align-items: baseline;
    padding: 0 14px 0 10px;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  @media (max-width: 700px) {
    .line {
      grid-template-columns: 40px 18px minmax(0, 1fr);
      padding: 10px 10px;
    }
    .side {
      grid-column: 3;
      justify-content: flex-start;
      padding: 6px 0 0;
    }
  }
</style>
