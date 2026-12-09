<script lang="ts">
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { nameOf } from '../lib/names'
  import { nodeLabel } from '../lib/nodes'
  import { sessionRunsOn } from '../lib/runtimes'
  import { store } from '../lib/store.svelte'
  import { sessionTone } from '../lib/tone'
  import type { PriorityLevel, WorkView } from '../lib/types'
  import { blockersLine, landingLine, priorityChip, taskName, workLabel, workState, workTone } from '../lib/work'

  // A task as Home's queue row: age | icon | title and its facts | what
  // opening it does. The lane it sits in says its state, so only in session
  // and published name theirs.
  let {
    item,
    titles,
    levels = [],
    project = null,
  }: {
    item: WorkView
    titles: Map<string, string>
    /** The node's priority names; without them a priority shows as its number. */
    levels?: PriorityLevel[]
    /** The project's name, when the list mixes projects. */
    project?: string | null
  } = $props()

  const state = $derived(workState(item))
  const holder = $derived(item.session_id ? store.sessions.get(item.session_id) : undefined)
  const look = $derived(workTone(item, !!holder && sessionTone(holder) === 'wait'))
  const lead = $derived(state === 'insession' || state === 'published' ? workLabel(item) : null)
  const facts = $derived.by(() => {
    const bits: { icon?: string; text: string }[] = []
    if (state === 'insession' && holder) {
      bits.push({ icon: ICON.execute, text: holder.phase })
      const runsOn = sessionRunsOn(holder, store.nodes)
      bits.push({ icon: ICON.harness, text: `${nodeLabel(store.nodes, holder.node_id)}${runsOn ? ` · ${runsOn}` : ''}` })
    }
    if (state === 'ready') bits.push(item.phase_plan_slug ? { icon: ICON.read, text: 'plan written' } : { text: 'no plan yet' })
    if (state === 'blocked' && item.readiness.state === 'blocked') bits.push({ text: blockersLine(item.readiness.by, titles) })
    const landed = landingLine(item)
    if (landed) bits.push({ text: landed })
    if (state === 'closed' && item.closed_by_session) bits.push({ text: `closed by ${nameOf('session', item.closed_by_session)}` })
    if (item.discovered_from) bits.push({ text: `discovered from ${taskName(item.discovered_from)}` })
    return bits
  })
  const acts = $derived(
    state === 'ready'
      ? item.phase_plan_slug
        ? ['Plan', 'Execute']
        : ['Plan']
      : state === 'insession'
        ? ['Session']
        : state === 'published' && item.change_state === 'merged'
          ? ['Accept']
          : ['Open'],
  )
</script>

<a class="qrow gutter tone-{look.tone}" href={state === 'insession' && item.session_id ? `/sessions/${item.session_id}` : `/tasks/${item.id}`}>
  <span class="age">{formatAge(item.created_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{look.icon}</span>
  <div>
    <div class="ti">{#if lead}<em>{lead}</em>{/if}{item.title}<span class="sid" title={item.id}>{taskName(item.id)}</span></div>
    <div class="qrow-meta">
      <span class="chip solid">{priorityChip(item.priority, levels)}</span>
      {#if project}<span><span class="i" aria-hidden="true">{ICON.repo}</span>{project}</span>{/if}
      {#each facts as f, i (i)}<span>{#if f.icon}<span class="i" aria-hidden="true">{f.icon}</span>{/if}{f.text}</span>{/each}
    </div>
  </div>
  <span class="side">{#each acts as a (a)}<span class="lnk">{a}</span>{/each}</span>
</a>
