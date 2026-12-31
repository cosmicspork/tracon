<script lang="ts">
  import { tick } from 'svelte'
  // The session transcript. Every row is one grid: the time since the session
  // started, an icon, what happened, and how long it took. The agent's own
  // words are in the sans face, everything the tools and the node did in the
  // mono one. Turns open with a header that says what the turn cost; a run of
  // calls folds to a chip per kind; an ask and its answer are one card; a long
  // quiet is a dashed row. lib/timeline.ts decides what goes where.
  import { SectionHeader, Segmented } from '@tracon/ui/svelte'
  import Name from './Name.svelte'
  import SavedContext from './SavedContext.svelte'
  import {
    eventLine,
    fallbackLine,
    senderName,
    gitFetchLine,
    groupLog,
    policyLine,
    groupRunning,
    providerErrorLine,
    repetitionLine,
    sessionImage,
    missingContext,
    missingLine,
    orientationLine,
    queuedDeliveries,
    queuedStatus,
    usageMismatchLine,
    usageUnmeteredLine,
    worktreeLine,
    worktreeNotes,
    worktreeOrigin,
    type LogEntry,
    type ToolEntry,
  } from '../lib/log'
  import { clock } from '../lib/clock.svelte'
  import { formatTokens } from '../lib/format'
  import { requestName } from '../lib/verdicts'
  import { shownEventLine } from '../lib/shown'
  import { callRow, callTarget, formatSpan, runMs, runRunning, transcript, type CallRow } from '../lib/transcript'
  import { hiddenAtOpen, revealEarlier, turnCount, turnWindow } from '../lib/transcript-window'
  import { renderMessage } from '../lib/markdown'
  import { CALL_ICON, ICON } from '../lib/icons'
  import { spendOf, spendWords, statusTone, type Subagent } from '../lib/subagents'
  import {
    askOutcome,
    askTitle,
    callIcon,
    callId,
    commandSegments,
    firstSentence,
    thoughtParts,
    forgeChecks,
    formatElapsed,
    gapText,
    liveStatus,
    MILESTONES,
    milestoneLook,
    operatorPrompt,
    outline,
    rowId,
    runChips,
    sessionStart,
    timeByState,
    timeline,
    timeTotals,
    turnChips,
    underFold,
    verifiedFor,
    writtenLines,
    type Ask,
    type Item,
    type TimeBucket,
  } from '../lib/timeline'
  import type { Event } from '../lib/types'

  let {
    events,
    openChunks,
    toolProgress,
    toolOutput = new Map(),
    root = null,
    onfocus = null,
    onmute = null,
    muted = new Set<string>(),
  }: {
    events: Event[]
    openChunks: Map<string, { kind: string; text: string }>
    toolProgress: Map<string, string>
    toolOutput?: Map<string, string>
    /** The session's worktree: paths inside it are shown from it. */
    root?: string | null
    /** Shows one sub-agent's own transcript, when the page can. */
    onfocus?: ((id: string) => void) | null
    /** Mutes a sender of `session_message` for this session, or lifts it. */
    onmute?: ((sender: string, label: string, mute: boolean) => void) | null
    /** The senders muted for this session. */
    muted?: Set<string>
  } = $props()

  const entries = $derived(groupLog(events, toolProgress, toolOutput))
  const items = $derived(timeline(entries, events))
  const start = $derived(sessionStart(events))

  // A long session opens on its latest turns. What is kept is how many turns
  // are hidden, so the tail grows without hiding more, and what the operator
  // has shown stays shown until the log is emptied for another session.
  const turns = $derived(turnCount(items))
  let hiddenTurns = $state<number | null>(null)
  $effect(() => {
    if (turns === 0) hiddenTurns = null
    else if (hiddenTurns === null) hiddenTurns = hiddenAtOpen(turns)
  })
  const visible = $derived(turnWindow(items, hiddenTurns ?? hiddenAtOpen(turns)))
  const nextEarlier = $derived(revealEarlier(visible.hidden).revealed)
  /** The phase the node's first prompt is for, as the session started on it. */
  const phase = $derived.by(() => {
    const p = events.find((e) => e.kind === 'session_started')?.payload.phase
    return typeof p === 'string' ? p : ''
  })
  // Where each message the operator queued mid-turn went, and whether the
  // session ended before it could go anywhere.
  const deliveries = $derived(queuedDeliveries(events))
  const lastState = $derived(String(events.findLast((e) => e.kind === 'state')?.payload.state ?? ''))
  const ended = $derived(['closed', 'killed_budget', 'failed'].includes(lastState))
  /** The record that ended the session, drawn as its closing row. */
  const finalState = $derived(ended ? events.findLast((e) => e.kind === 'state') : undefined)

  /** How much of the transcript to show. Not kept: each visit starts on the default. */
  type Density = 'milestones' | 'notes' | 'every'
  let density = $state<Density>('notes')
  const DENSITY_OPTIONS: { value: Density; label: string }[] = [
    { value: 'milestones', label: 'Milestones' },
    { value: 'notes', label: 'Notes + runs' },
    { value: 'every', label: 'Every call' },
  ]

  // Only a session still going reads the clock, so a finished one does not
  // re-render every second.
  const now = $derived(ended ? 0 : clock.now)
  const live = $derived(ended ? null : liveStatus(items, now))
  const lastAt = $derived(events.length ? events[events.length - 1].at_ms : 0)
  const spans = $derived(timeByState(events, ended ? lastAt : Math.max(lastAt, now)))
  const totals = $derived(timeTotals(spans))
  const spent = $derived(spans.reduce((n, s) => n + s.ms, 0))
  const jumps = $derived(outline(items))
  const BUCKETS: TimeBucket[] = ['running', 'waiting', 'other']
  const BUCKET: Record<TimeBucket, [string, string]> = {
    running: ['agent working', 'acc'],
    waiting: ['waiting on you', 'wait'],
    other: ['everything else', 'dim'],
  }

  function queuedLine(e: Event): string {
    const delivery = deliveries.get(String(e.payload.message_id ?? ''))
    const at = delivery ? new Date(delivery.at_ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : ''
    return queuedStatus(delivery, ended, at)
  }

  function queuedCount(e: Event): number {
    return Array.isArray(e.payload.queued) ? e.payload.queued.length : 0
  }

  // The saved contexts opened so far, by event: each is read only once opened.
  let openSaves = $state(new Set<number>())
  function toggleSaved(seq: number, open: boolean) {
    const next = new Set(openSaves)
    if (open) next.add(seq)
    else next.delete(seq)
    openSaves = next
  }

  let el = $state<HTMLElement | null>(null)
  let pinned = $state(true)

  // Follow the stream unless the operator has scrolled up to read.
  $effect(() => {
    void items.length
    void openChunks
    if (pinned && el) el.scrollTop = el.scrollHeight
  })

  function onScroll() {
    if (!el) return
    pinned = el.scrollHeight - el.scrollTop - el.clientHeight < 40
  }

  function text(e: Event): string {
    return typeof e.payload.text === 'string' ? e.payload.text : ''
  }

  function at(ms: number): string {
    return ms > 0 && start > 0 ? formatElapsed(ms - start) : ''
  }

  /// "running · 9s", "0.4s": how long a call took, and that it is still going.
  function callMeta(c: { state: CallRow['state']; ms: number | null; note?: string }): string {
    const span = c.ms !== null ? formatSpan(c.ms) : ''
    return [c.note ?? '', c.state === 'running' ? 'running' : '', span].filter(Boolean).join(' · ')
  }

  /// Where a call is drawn in a run: no time when it shares the second the
  /// row above it shows.
  function runTimes(rows: CallRow[], from: number): string[] {
    let last = at(from)
    return rows.map((c) => {
      const t = at(c.entry.call.at_ms)
      if (t === last) return ''
      last = t
      return t
    })
  }

  /// What scrolls the log: the log itself where the layout bounds it, else
  /// an ancestor that does, else the page.
  function scroller(): HTMLElement | null {
    for (let node = el; node; node = node.parentElement) {
      const flow = getComputedStyle(node).overflowY
      if ((flow === 'auto' || flow === 'scroll') && node.scrollHeight > node.clientHeight) return node
    }
    return null
  }

  /// Shows the next earlier turns, or all of them, and keeps the row that
  /// was first on the page where it was: the new rows go in above it.
  async function showEarlier(all = false) {
    const first = el?.querySelector<HTMLElement>('.earlier + *') ?? null
    const top = first?.getBoundingClientRect().top ?? 0
    pinned = false
    hiddenTurns = all ? 0 : revealEarlier(visible.hidden).hidden
    await tick()
    if (!first) return
    const moved = first.getBoundingClientRect().top - top
    if (!moved) return
    const box = scroller()
    if (box) box.scrollTop += moved
    else window.scrollBy(0, moved)
  }

  async function jump(target: string, ev: MouseEvent) {
    ev.preventDefault()
    const find = () => el?.querySelector<HTMLElement>(`#${CSS.escape(target)}`)
    let row = find()
    // The outline lists every turn: one that is hidden is shown first.
    if (!row && visible.hidden > 0) {
      hiddenTurns = 0
      await tick()
      row = find()
    }
    if (!row) return
    for (let d = row.parentElement?.closest('details'); d; d = d.parentElement?.closest('details')) d.open = true
    pinned = false
    row.scrollIntoView({ block: 'center' })
  }

  /// `o` opens every run on the screen, or folds them all when every one is
  /// already open; `f` goes to the next failed call. Not while typing: the
  /// composer is on the same screen.
  function onKey(e: KeyboardEvent) {
    if ((e.key !== 'o' && e.key !== 'f') || e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented || !el) return
    const target = e.target as HTMLElement | null
    if (target?.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"]')) return
    if (e.key === 'o') {
      const runs = [...el.querySelectorAll<HTMLDetailsElement>('details.run')]
      if (!runs.length) return
      const open = !runs.every((d) => d.open)
      for (const d of runs) d.open = open
      return
    }
    const failed = [...el.querySelectorAll<HTMLElement>('.failed-call')].filter((f) => f.offsetParent !== null)
    if (!failed.length) return
    const top = el.getBoundingClientRect().top + el.clientHeight / 2
    const next = failed.find((f) => f.getBoundingClientRect().top > top + 4) ?? failed[0]
    pinned = false
    next.scrollIntoView({ block: 'center' })
  }

  /** In the `Milestones` view, only what changed the session's course. */
  function shown(item: Item): boolean {
    if (density !== 'milestones') return true
    if (item.type !== 'entry') return true
    if (item.report) return true
    if (item.entry.kind === 'tools') return item.entry.tools!.some((t) => t.subagent || t.subagents?.length || t.result?.payload.status === 'failed' || t.result?.payload.status === 'error')
    const e = item.entry.event!
    return MILESTONES.has(e.kind) || e === finalState
  }

  /// The line for a record with no markup of its own here, before
  /// eventLine's: its tone and its words.
  function specialLine(e: Event): { tone: string; text: string } | null {
    const p = e.payload
    switch (e.kind) {
      case 'check_queued':
        return { tone: 'wait', text: `checks queued${p.position ? ` · ${p.position} in line` : ''} · ${p.reason ? `the machine had no room: ${p.reason}` : 'the node runs its checks one at a time while it is short of room'}` }
      case 'check_held':
        return { tone: 'crit', text: `checks held · no room for them ${p.short_of_room} times · ${p.reason} · not rejected; submitting the commit again queues them again` }
      case 'check_cancelled':
        return { tone: 'crit', text: `checks cancelled · ${p.reason} · nothing was verified` }
      case 'check_not_runnable':
        return { tone: 'crit', text: `not runnable · ${p.command} · ${p.missing_tool ?? 'its command'} is not in ${p.image} (${p.image_source}) · an environment problem` }
      case 'repetition':
        return { tone: 'wait', text: repetitionLine(p) }
      case 'late_refused':
        return { tone: 'sys', text: `refused · ${p.what} arrived after the session was ${p.state}` }
      case 'provider_error':
        return { tone: 'wait', text: providerErrorLine(p) }
      case 'gateway_refused':
        return { tone: 'crit', text: `model call refused · ${p.provider} · ${p.reason}` }
      case 'git_fetch':
        return { tone: 'mark', text: gitFetchLine(p) }
      case 'workspace_changed':
        return { tone: 'wait', text: `workspace changed by the harness · ${p.action} · anything bound to the tree as it was no longer holds` }
      case 'ceiling':
        return { tone: 'crit', text: `channel at its daily ceiling · ${formatTokens(Number(p.usage_today))} of ${formatTokens(Number(p.ceiling))} tokens · model calls refused` }
      case 'usage_mismatch':
        return { tone: 'wait', text: usageMismatchLine(p) }
      case 'usage_unmetered':
        return { tone: 'wait', text: usageUnmeteredLine(p) }
      case 'host_suspended':
        return { tone: 'wait', text: `the machine slept for ${Math.max(1, Math.round(Number(p.asleep_ms) / 60_000))} min${p.turn_active ? ' in the middle of a turn' : ''} · waiting cards kept their time${p.inhibitor_held ? ' · it was asked to stay awake' : ''}` }
      case 'state':
        return { tone: 'sys', text: `→ ${p.state === 'killed_budget' ? 'stopped at its budget' : String(p.state).replaceAll('_', ' ')}` }
      case 'error':
        return { tone: 'crit', text: String(p.error ?? JSON.stringify(p)) }
      case 'tool_result':
        return { tone: 'sys', text: `${String(p.title ?? e.ref_id ?? 'tool')} · ${String(p.status ?? 'done')}${p.truncated === true ? ' · output truncated' : ''}` }
      case 'policy_denied':
        return { tone: 'crit', text: policyLine(e) }
      case 'policy_allowed':
        return { tone: 'wait', text: policyLine(e) }
      case 'worktree':
        return { tone: 'sys', text: worktreeLine(p) }
      case 'scheduled_start':
        return { tone: 'sys', text: `started by the schedule ${p.name}${p.manual ? ', run by hand' : p.rule ? ` · ${p.rule}` : ''}` }
      case 'session_started':
        return { tone: 'sys', text: `harness started · ${p.model}${p.phase ? ` · ${p.phase}` : ''}${sessionImage(p)}` }
      case 'orientation':
        return { tone: 'sys', text: orientationLine(p) }
      default:
        return null
    }
  }

  function askLink(ask: Ask): string {
    return `/approvals/${encodeURIComponent(ask.approval || ask.key)}`
  }

  function lone(tools: ToolEntry[], index: number, list: Item[]): boolean {
    return tools.length === 1 && index < list.length - 1
  }
</script>

<svelte:window onkeydown={onKey} />

{#snippet cmd(command: string)}
  {#each commandSegments(command) as s, k (k)}<span class={s.tone === 'head' ? 'b' : s.tone === 'op' ? 'op' : ''}>{s.text}</span>{/each}
{/snippet}

{#snippet callContent(c: CallRow)}
  {@const icon = callIcon(c.entry)}
  {#if icon === 'execute'}
    {@const command = callTarget(c.entry.call.payload.raw_input, root)}
    {#if command}{@render cmd(command)}{:else}{c.text}{/if}
  {:else if icon === 'write'}
    {@const lines = writtenLines(c.entry)}
    <span class="b">{callTarget(c.entry.call.payload.raw_input, root) || c.text}</span>{#if lines !== null}{' '}<span class="ok">+{lines}</span>{/if}
    <span class="dim">new file</span>
  {:else}
    {c.text}
  {/if}
{/snippet}

{#snippet callLine(c: CallRow, time = '')}
  {@const icon = callIcon(c.entry)}
  {@const failed = c.state === 'failed'}
  {@const running = c.state === 'running'}
  <details class="call" class:failed-call={failed} id={callId(c.entry)}>
    <summary class="r gutter" class:tone-flat={failed} class:tone-crit={failed}>
      <span class="t">{time}</span>
      <span class="i" class:crit={failed} class:wait={running} class:acc={!failed && !running && ['node', 'write', 'edit', 'mcp', 'subagent'].includes(icon)}
        >{#if running}<span class="spin">{ICON.ring_or_spinner}</span>{:else if failed}{ICON.failed}{:else}{CALL_ICON[icon]}{/if}</span
      >
      <span class="c">
        {@render callContent(c)}
        {#if c.error}<span class="err">{c.error}</span>{/if}
        {#if c.tail}<span class="tail">{c.tail}</span>{/if}
      </span>
      <span class="m" class:crit={failed} class:wait={running}>{callMeta(c)}</span>
    </summary>
    <div class="out">{c.output || 'no output recorded'}{c.truncated ? '\n… the node keeps only the start of a long output' : ''}</div>
  </details>
  {#if c.entry.subagent}
    {@render subagentLine(c.entry.subagent)}
  {/if}
  {#if c.entry.children?.length}
    <!-- A subagent's own calls and asks, under the call that spawned it. -->
    {@render childLog(c.entry.children, c.state === 'running')}
  {/if}
  {#each c.entry.subagents ?? [] as one (one.state.id)}
    <!-- Each sub-agent of a batch, with its own calls under its line. -->
    {@render subagentLine(one.state)}
    {#if one.children.length}
      {@render childLog(one.children, one.state.status === 'working')}
    {/if}
  {/each}
{/snippet}

{#snippet subagentLine(sub: Subagent)}
  <!-- A sub-agent as it stands: shown at every density, and the way into
       its own transcript. -->
  <div class="r gutter subagent">
    <span class="t"></span>
    <span class="i {statusTone(sub.status)}">{sub.status === 'working' ? ICON.ring_or_spinner : sub.status === 'failed' ? ICON.failed : sub.status === 'done' || sub.status === 'idle' ? ICON.passed : ICON.subagent}</span>
    <span class="c"
      >{#if onfocus}<button class="lnk" type="button" onclick={() => onfocus(sub.id)}>{sub.name}</button>{:else}{sub.name}{/if} · {sub.agent_type} · <span class={statusTone(sub.status)}>{sub.status}</span>{sub.last_activity ? ` · last ${sub.last_activity}` : ''}</span
    >
    <span class="m">{spendWords(spendOf(sub))}</span>
  </div>
{/snippet}

{#snippet childLog(children: LogEntry[], running: boolean)}
  <div class="child">
    {#each children as sub, k (sub.event?.seq ?? `sub-${k}`)}
      {#if sub.kind === 'tools'}
        {#each transcript(sub.tools!, root, running ? clock.now : 0) as row, j (j)}
          {#if row.kind === 'call'}
            {@render callLine(row.call)}
          {:else}
            {#each row.calls as rc (rc.entry.call.seq)}
              {@render callLine(rc)}
            {/each}
          {/if}
        {/each}
      {:else if sub.event?.kind === 'permission_request'}
        <div class="r gutter"><span class="t"></span><span class="i wait">{ICON.ask}</span><span class="c wait">permission · {sub.event.payload.title}</span><span class="m"></span></div>
      {:else if sub.event}
        {@const line = eventLine(sub.event) ?? fallbackLine(sub.event)}
        <div class="r gutter"><span class="t"></span><span class="i"></span><span class="c {line.tone}">{line.text}</span><span class="m"></span></div>
      {/if}
    {/each}
  </div>
{/snippet}

{#snippet runRows(tools: ToolEntry[], tnow: number)}
  {@const rows = transcript(tools, root, tnow)}
  {@const times = runTimes(
    rows.map((r) => (r.kind === 'call' ? r.call : r.calls[0])),
    tools[0].call.at_ms,
  )}
  {#each rows as row, j (j)}
    {#if row.kind === 'call'}
      {@render callLine(row.call, times[j])}
    {:else}
      <details class="call reads">
        <summary class="r gutter" class:tone-flat={row.state === 'failed'} class:tone-crit={row.state === 'failed'}>
          <span class="t">{times[j]}</span>
          <span class="i" class:crit={row.state === 'failed'}>{ICON.read}</span>
          <span class="c">{row.text.replace(/^Read \d+ files · /, '')}</span>
          <span class="m">{row.calls.length} files{row.ms !== null ? ` · ${formatSpan(row.ms)}` : ''}</span>
        </summary>
        <div class="calls">
          {#each row.calls as c (c.entry.call.seq)}
            {@render callLine(c)}
          {/each}
        </div>
      </details>
    {/if}
  {/each}
{/snippet}

{#snippet milestone(e: Event)}
  {@const look = milestoneLook(e)}
  {@const p = e.payload}
  {#if e.kind === 'check_result'}
    {@const verified = verifiedFor(events, e)}
    <details class="fold ms" id={rowId(e)} open={p.ok !== true}>
      <summary class="r gutter {look.wash ? `tone-flat tone-${look.wash}` : ''}">
        <span class="t">{at(e.at_ms)}</span><span class="i {look.tone}">{look.glyph}</span>
        <span class="c"
          ><span class="ink">{p.command}</span> <span class={p.ok ? 'ok' : 'crit'}>{p.ok ? 'passed' : 'failed'}</span>
          <span class="op">·</span> exit {p.exit ?? 'none'}{#if verified}
            {@const sha = String(verified.payload.head_sha ?? '')}
            <span class="op">·</span> candidate {sha.slice(0, 8)} verified{verified.payload.reused === true ? ' · evidence reused' : ''}{/if}
          <span class="chev"></span></span
        >
        <span class="m">{formatSpan(Number(p.ms ?? 0))}</span>
      </summary>
      {#if p.failures}
        <div class="body failures"><span class="label">what failed</span>{'\n'}{p.failures}</div>
        <div class="body"><span class="label">end of the output</span>{'\n'}{p.tail || '(no output)'}</div>
      {:else}
        <div class="body">{p.tail || '(no output)'}</div>
      {/if}
    </details>
  {:else}
    <div class="r gutter ms {look.wash ? `tone-flat tone-${look.wash}` : ''}" id={rowId(e)}>
      <span class="t">{at(e.at_ms)}</span><span class="i {look.tone}">{look.glyph}</span>
      <span class="c">
        {#if e.kind === 'check_started'}
          <span class="ink">submitted for review</span>{#if p.head_sha}
            <span class="op">·</span> <span class="acc">{ICON.commit}</span> {String(p.head_sha).slice(0, 8)}{/if}
          <span class="op">·</span> <span class="dim">{ICON.check}</span> {((p.commands as string[]) ?? []).join(' · ')} started
        {:else if e.kind === 'review_rejected'}
          <span class="crit">submission refused</span> <span class="op">·</span> {p.reason}
        {:else if e.kind === 'review_verdict'}
          <span class="ink">AI reviewer · {p.verdict}</span> <span class="op">·</span> {p.summary}
        {:else if e.kind === 'review_decision'}
          {@const line = eventLine(e)}
          <span class="ink">{line?.text}</span>
        {:else if e.kind === 'published'}
          {@const url = String(p.url ?? '')}
          <span class="ink">published</span>{#if url}{' '}<span class="op">·</span> <a href={url} target="_blank" rel="noopener">{requestName(url) ?? url}</a>{/if}
        {:else if e.kind === 'work_shown'}
          {shownEventLine(p)}
        {:else if e.kind === 'plan_artifact'}
          <span class="ink">plan written</span> <span class="op">·</span>
          {#if p.slug}<span title="the document an older release wrote the plan as">{p.slug}</span> <span class="op">·</span>{' '}{/if}ends the phase
        {:else if e.kind === 'work_closed'}
          work closed{p.summary ? ` · ${p.summary}` : ''}
        {:else if e.kind === 'forge_follow'}
          {@const changes = Array.isArray(p.changes) ? (p.changes as string[]) : []}
          {@const url = typeof p.url === 'string' ? p.url : null}
          {@const checks = Object.entries(forgeChecks(p))}
          <span class="ink">{changes.join(' · ') || 'on the forge'}</span>{#if url}{' '}<span class="op">·</span> <a href={url} target="_blank" rel="noopener">{requestName(url) ?? 'the request'}</a>{/if}
          {#if checks.length}
            <span class="checks"
              >{#each checks as [name, state] (name)}<span class="check"
                  ><span class={state === 'passed' ? 'ok' : state === 'failed' ? 'crit' : 'wait'}
                    >{state === 'passed' ? ICON.check_mark : state === 'failed' ? ICON.cross : ICON.ring_or_spinner}</span
                  >{name}</span
                >{/each}</span
            >
          {/if}
        {/if}
      </span>
      <span class="m"></span>
    </div>
  {/if}
{/snippet}

{#snippet boot(list: Event[])}
  {@const worktree = list.find((e) => e.kind === 'worktree')}
  {@const prepared = list.find((e) => e.kind === 'workspace_prepared')}
  {@const placements = list.filter((e) => e.kind === 'placement')}
  {@const orientation = list.find((e) => e.kind === 'orientation')}
  {@const started = list.find((e) => e.kind === 'session_started')}
  {@const scheduled = list.find((e) => e.kind === 'scheduled_start')}
  {@const first = list[0]}
  {#if scheduled}
    <div class="r gutter">
      <span class="t">{at(scheduled.at_ms)}</span><span class="i">{ICON.duration}</span><span class="c"
        >{eventLine(scheduled)?.text}</span
      ><span class="m"></span>
    </div>
  {/if}
  {#if worktree || prepared || placements.length}
    {@const failed = Boolean(prepared?.payload.detail)}
    {@const notes = worktree ? worktreeNotes(worktree.payload) : []}
    {@const line = [
      prepared ? eventLine(prepared)?.text : worktree ? worktreeLine(worktree.payload) : '',
      ...placements.map((e) => eventLine(e)?.text ?? ''),
    ]
      .filter(Boolean)
      .join(' · ')}
    {@const detail = [prepared?.payload.detail, ...(prepared ? notes : []), worktree ? worktreeOrigin(worktree.payload) : '']
      .filter(Boolean)
      .join('\n\n')}
    {#if detail}
      <details class="fold" open={failed || notes.length > 0}>
        <summary class="r gutter">
          <span class="t">{at(first.at_ms)}</span><span class="i" class:crit={failed}>{ICON.branch}</span>
          <span class="c" class:crit={failed}>{line} <span class="chev"></span></span><span class="m"></span>
        </summary>
        <div class="body">{detail}</div>
      </details>
    {:else}
      <div class="r gutter"><span class="t">{at(first.at_ms)}</span><span class="i">{ICON.branch}</span><span class="c">{line}</span><span class="m"></span></div>
    {/if}
  {/if}
  {#if orientation}
    {@const missing = missingContext(orientation.payload)}
    <details class="fold">
      <summary class="r gutter">
        <span class="t"></span><span class="i">{ICON.orientation}</span>
        <span class="c" class:wait={missing.length > 0}>{orientationLine(orientation.payload)} <span class="chev"></span></span><span class="m"></span>
      </summary>
      <div class="body">
        {#if missing.length > 0}
          <!-- Named, not flagged: the operator can see whether the guide
               the session needed was one of the ones it did not get. -->
          <ul class="missing">
            {#each missing as m (m.what)}
              <li>{missingLine(m)}</li>
            {/each}
          </ul>
        {/if}
        {orientation.payload.text}
      </div>
    </details>
  {/if}
  {#if started}
    {@const p = started.payload}
    <div class="r gutter">
      <span class="t"></span><span class="i">{ICON.harness}</span>
      <span class="c">harness started <span class="op">·</span> {p.model}{p.phase ? ` · ${p.phase}` : ''}{p.policy_version != null ? ` · policy v${p.policy_version}` : ''}{sessionImage(p)}</span>
      <span class="m"></span>
    </div>
  {/if}
{/snippet}

{#snippet ask(a: Ask)}
  {@const anchor = a.refused ?? a.request}
  {@const pending = a.state === 'pending'}
  {@const settled = a.answer ?? a.expired}
  <div class="r gutter ms ask tone-flat tone-{pending ? 'wait' : a.state === 'allowed' ? 'ok' : 'crit'}" id={anchor ? rowId(anchor) : undefined}>
    <span class="t">{at(a.at_ms)}</span>
    <span class="i {pending ? 'wait' : a.state === 'allowed' ? 'ok' : 'crit'}">{ICON.ask}</span>
    <span class="c">
      <span class="ink">{askTitle(a)}</span>{#if a.request && a.refused}{' '}<span class="op">·</span> you were asked{/if}
      {#if pending}
        <br /><span class="wait">asked {formatSpan(Math.max(0, clock.now - a.at_ms))} ago</span>
        <span class="op">·</span> <a href={askLink(a)}>Open the card</a>
      {:else}
        <br /><span class={a.state === 'allowed' ? 'ok' : 'crit'}>{a.state === 'allowed' ? ICON.check_mark : ICON.cross} {askOutcome(a)}</span>
      {/if}
    </span>
    <span class="m wait">{#if settled}{ICON.waiting} {formatSpan(settled.at_ms - a.at_ms)}{/if}</span>
  </div>
{/snippet}

<div class="transcript">
  <div class="bar">
    <Segmented compact label="How much of the transcript to show" options={DENSITY_OPTIONS} value={density} onchange={(d) => (density = d)} />
    <div class="keys">
      <span><kbd class="outline">o</kbd> fold runs</span>
      <span><kbd class="outline">f</kbd> next failure</span>
    </div>
  </div>

  <div class="body-wrap">
    <div class="log" bind:this={el} onscroll={onScroll}>
      {#if visible.hidden > 0}
        <div class="earlier">
          <span class="ln"></span>
          <button type="button" onclick={() => showEarlier()}>show {nextEarlier} earlier {nextEarlier === 1 ? 'turn' : 'turns'}</button>
          <span>· {visible.hidden} hidden</span>
          {#if visible.hidden > nextEarlier}<button type="button" onclick={() => showEarlier(true)}>show all</button>{/if}
          <span class="ln"></span>
        </div>
      {/if}
      {#each visible.items as item, at_i (item.type === 'turn' ? item.id : item.type === 'entry' ? (item.entry.event?.seq ?? `tools-${item.entry.tools?.[0]?.call.seq ?? at_i + visible.offset}`) : `${item.type}-${item.at_ms}-${at_i + visible.offset}`)}
        {@const i = at_i}
        {#if !shown(item)}
          <!-- Left out of this view. -->
        {:else if item.type === 'boot'}
          <div class="boot">{@render boot(item.events)}</div>
        {:else if item.type === 'turn'}
          {@const summary = item.summary}
          <SectionHeader variant="pill" tag="span" rule="solid" class="turn" id={item.id}>
            turn {item.n}
            {#snippet aside()}
              {#if summary}
                <span class="chips">
                  {#each turnChips(summary) as chip, k (k)}
                    <span class="chip solid tchip">{#if k === 0 && summary.ms !== null}<span class="dim">{ICON.duration}</span>{/if}{chip}</span>
                  {/each}
                </span>
              {/if}
            {/snippet}
          </SectionHeader>
        {:else if item.type === 'gap'}
          <div class="gap" class:waiting={item.gap.waiting}><span class="ln"></span><span>{#if item.gap.waiting}{ICON.waiting}{' '}{/if}{gapText(item.gap)}</span><span class="ln"></span></div>
        {:else if item.type === 'ask'}
          {@render ask(item.ask)}
        {:else if item.entry.kind === 'leaf'}
          {@const e = item.entry.event!}
          {#if (e.kind === 'user_prompt' || e.kind === 'prompt_queued') && e.payload.origin === 'agent'}
            <!-- Another agent's message: its session_message row says whose it is. -->
          {:else if e.kind === 'session_message' && e.payload.direction === 'in'}
            {@const from = (e.payload.from ?? {}) as Record<string, unknown>}
            {@const sender = String(e.payload.sender ?? '')}
            <div class="r gutter" id={rowId(e)}>
              <span class="t">{at(e.at_ms)}</span><span class="i acc">{ICON.node_tool}</span>
              <div class="say md agentmsg">
                <div class="dim">
                  message from an agent · {senderName(from)} · not from you, and it grants nothing
                  {#if onmute && sender}
                    · <button class="lnk" type="button" onclick={() => onmute(sender, String(from.name ?? ''), !muted.has(sender))}>{muted.has(sender) ? 'unmute' : 'mute'}</button>
                  {/if}
                </div>
                {@html renderMessage(String(e.payload.text ?? ''))}
              </div>
              <span class="m"></span>
            </div>
          {:else if e.kind === 'user_prompt' && queuedCount(e) > 0}
            <!-- The text is on the queued lines above, each saying where it went. -->
            <div class="r gutter" id={rowId(e)}><span class="t">{at(e.at_ms)}</span><span class="i acc">{ICON.operator}</span><span class="c">{queuedCount(e) === 1 ? 'your queued message' : `your ${queuedCount(e)} queued messages`} sent as the next prompt</span><span class="m"></span></div>
          {:else if e.kind === 'user_prompt' && !operatorPrompt(e)}
            <!-- Not the operator's words: what the node told the session, in its own lane. -->
            <details class="fold" id={rowId(e)}>
              <summary class="r gutter">
                <span class="t">{at(e.at_ms)}</span><span class="i">{ICON.node_tool}</span>
                <span class="c"
                  >{#if e.payload.origin === 'kickoff'}{phase ? `the node's prompt for the ${phase} phase` : "the node's first prompt"}{:else}the node told the session: <span class="ink">{firstSentence(text(e))}</span>{/if}
                  <span class="chev"></span></span
                ><span class="m"></span>
              </summary>
              <div class="body md">{@html renderMessage(text(e))}</div>
            </details>
          {:else if e.kind === 'user_prompt'}
            <div class="r gutter you" id={rowId(e)}><span class="t">{at(e.at_ms)}</span><span class="i acc">{ICON.operator}</span><div class="say md">{@html renderMessage(text(e))}</div><span class="m"></span></div>
          {:else if e.kind === 'prompt_queued'}
            <div class="r gutter you" id={rowId(e)}>
              <span class="t">{at(e.at_ms)}</span><span class="i acc">{ICON.operator}</span>
              <div class="say md">{@html renderMessage(text(e))}<div class="qmeta" class:wait={!deliveries.has(String(e.payload.message_id ?? ''))}>{queuedLine(e)}</div></div>
              <span class="m"></span>
            </div>
          {:else if e.kind === 'message'}
            <div class="r gutter" class:report={item.report} id={rowId(e)}>
              <span class="t">{at(e.at_ms)}</span><span class="i acc">{item.report ? ICON.report_message : ''}</span>
              <div class="md {item.report ? 'rep' : 'say'}">{@html renderMessage(text(e))}</div><span class="m"></span>
            </div>
          {:else if e.kind === 'thought'}
            {@const thought = thoughtParts(text(e))}
            {#if thought.body}
              <!-- Folded under its header: a reasoning summary's own title, or
                   its first sentence. -->
              <details class="fold" id={rowId(e)}>
                <summary class="r gutter"><span class="t">{at(e.at_ms)}</span><span class="i dim">{ICON.thought_or_model}</span><span class="c"><span class="th">{thought.title}</span> <span class="chev"></span></span><span class="m"></span></summary>
                <div class="body md th">{@html renderMessage(thought.body)}</div>
              </details>
            {:else}
              <div class="r gutter" id={rowId(e)}><span class="t">{at(e.at_ms)}</span><span class="i dim">{ICON.thought_or_model}</span><div class="th">{thought.title}</div><span class="m"></span></div>
            {/if}
          {:else if MILESTONES.has(e.kind)}
            {#if e.kind !== 'forge_follow' || (Array.isArray(e.payload.changes) && e.payload.changes.length)}
              {@render milestone(e)}
            {/if}
          {:else if e === finalState}
            <div class="r gutter ms" class:tone-flat={lastState !== 'closed'} class:tone-crit={lastState !== 'closed'} id={rowId(e)}>
              <span class="t">{at(e.at_ms)}</span><span class="i" class:crit={lastState !== 'closed'}>{lastState === 'closed' ? ICON.closed : ICON.failed}</span>
              <span class="c">session {lastState === 'killed_budget' ? 'stopped at its budget' : lastState.replaceAll('_', ' ')}</span><span class="m"></span>
            </div>
          {:else if e.kind === 'cloning'}
            <div class="r gutter"><span class="t">{at(e.at_ms)}</span><span class="i">{ICON.branch}</span><span class="c dim">cloning {e.payload.repo} from its forge · once on this node, before the workspace is made</span><span class="m"></span></div>
          {:else if e.kind === 'repo_image' && e.payload.tools === true}
            <div class="r gutter"><span class="t">{at(e.at_ms)}</span><span class="i">{ICON.cost_or_image}</span><span class="c dim">building the node's tools image ([sandbox] build) · every repository's image and session starts from it; minutes the first time</span><span class="m"></span></div>
          {:else if e.kind === 'repo_image'}
            <div class="r gutter"><span class="t">{at(e.at_ms)}</span><span class="i">{ICON.cost_or_image}</span><span class="c dim">building the repository's image · the harness starts in it when it is ready, which takes minutes the first time</span><span class="m"></span></div>
          {:else if e.kind === 'check_prepared' && e.payload.ok !== true && (e.payload.message || e.payload.tail)}
            <!-- A failed preparation keeps what it said behind the line. -->
            <details class="fold" open>
              <summary class="r gutter tone-flat tone-crit"><span class="t">{at(e.at_ms)}</span><span class="i crit">{ICON.failed}</span><span class="c crit">{eventLine(e)?.text} <span class="chev"></span></span><span class="m"></span></summary>
              <div class="body">{[e.payload.message, e.payload.tail].filter(Boolean).join('\n\n')}</div>
            </details>
          {:else if e.kind === 'context_saved' && !e.payload.error && typeof e.payload.index === 'number'}
            <!-- The conversation as it was before the compaction or restart,
                 read from the session's harness-state package when opened. -->
            <details class="fold" ontoggle={(ev) => toggleSaved(e.seq, (ev.currentTarget as HTMLDetailsElement).open)}>
              <summary class="r gutter"><span class="t">{at(e.at_ms)}</span><span class="i"></span><span class="c dim">{eventLine(e)?.text} <span class="chev"></span></span><span class="m"></span></summary>
              {#if openSaves.has(e.seq)}
                <div class="body"><SavedContext sessionId={e.session_id} index={e.payload.index} /></div>
              {/if}
            </details>
          {:else if e.kind === 'context_compacted' && e.payload.summary}
            <!-- What the model now works from in place of the earlier transcript. -->
            <details class="fold">
              <summary class="r gutter"><span class="t">{at(e.at_ms)}</span><span class="i"></span><span class="c dim">{eventLine(e)?.text} <span class="chev"></span></span><span class="m"></span></summary>
              <div class="body">{e.payload.summary}</div>
            </details>
          {:else if e.kind === 'provider_error' && typeof e.payload.frame === 'string' && e.payload.frame}
            <!-- A retry that named no cause keeps what the harness sent. -->
            <details class="fold">
              <summary class="r gutter"><span class="t">{at(e.at_ms)}</span><span class="i wait">{ICON.warning}</span><span class="c wait">{providerErrorLine(e.payload)} <span class="chev"></span></span><span class="m"></span></summary>
              <div class="body raw">{e.payload.frame}</div>
            </details>
          {:else if e.kind === 'pipeline_follow'}
            {@const changes = Array.isArray(e.payload.changes) ? (e.payload.changes as string[]) : []}
            {@const url = typeof e.payload.url === 'string' ? e.payload.url : null}
            {#if changes.length}
              <div class="r gutter" id={rowId(e)}>
                <span class="t">{at(e.at_ms)}</span><span class="i" class:crit={e.payload.status === 'failed'}>{ICON.forge}</span>
                <span class="c" class:crit={e.payload.status === 'failed'}>{e.payload.provider === 'github' ? 'run' : 'pipeline'} {e.payload.pipeline_id} · {changes.join(' · ')}{#if url}{' · '}<a href={url} target="_blank" rel="noopener">open</a>{/if}</span>
                <span class="m"></span>
              </div>
            {/if}
          {:else}
            {@const special = specialLine(e)}
            {@const line = special ? { ...special, href: undefined, link: undefined, id: undefined } : (eventLine(e) ?? fallbackLine(e))}
            {@const external = line.href?.startsWith('http') ?? false}
            <div class="r gutter" class:tone-flat={line.tone === 'crit'} class:tone-crit={line.tone === 'crit'} id={rowId(e)}>
              <span class="t">{at(e.at_ms)}</span>
              <span class="i {line.tone}">{line.tone === 'crit' ? ICON.failed : line.tone === 'wait' ? ICON.warning : line.tone === 'ok' ? ICON.passed : ''}</span>
              <span class="c {line.tone}"
                >{line.text}{#if line.href && line.id}{' · '}<Name id={line.id} label={line.link} href={line.href} />{:else if line.href}{' · '}<a href={line.href} target={external ? '_blank' : undefined} rel={external ? 'noopener' : undefined}>{line.link ?? 'open'}</a>{/if}</span
              >
              <span class="m"></span>
            </div>
          {/if}
        {:else}
          {@const tools = item.entry.tools!}
          {@const going = groupRunning(tools)}
          {@const tnow = going ? clock.now : 0}
          {#if density === 'milestones'}
            <!-- Only the failed calls of a run. -->
            {#each tools.filter((t) => t.subagent || t.subagents?.length || t.result?.payload.status === 'failed' || t.result?.payload.status === 'error') as t (t.call.seq)}
              {@render callLine(callRow(t, root, tnow), at(t.call.at_ms))}
            {/each}
          {:else if lone(tools, i, visible.items)}
            <!-- A lone call is its own line only once something has followed it:
                 the log's last run may still grow, and drawing its first call in
                 full only to fold it when the second arrives flashed every run. -->
            <div class="calls">{@render callLine(callRow(tools[0], root, tnow), at(tools[0].call.at_ms))}</div>
          {:else}
            {@const ms = runMs(tools, tnow)}
            {@const { chips, failed } = runChips(tools)}
            {@const running = new Set(going ? runRunning(tools, root, tnow).map((c) => c.entry) : [])}
            {@const folded = new Set(underFold(tools, running))}
            <!-- A call that started a sub-agent stays in view too, in order. -->
            {@const kept = tools.filter((t) => folded.has(t) || t.subagent || t.subagents?.length)}
            <!-- Folded unless the operator opens it, or asked for every call:
                 binding `open` to the run still going sprang it open at every
                 call and shut at every result. -->
            <details class="run" open={density === 'every'}>
              <summary class="r gutter" title="o opens or folds every run">
                <span class="t">{at(tools[0].call.at_ms)}</span>
                <span class="i chev"></span>
                <span class="chips">
                  {#each chips as chip (chip.icon)}
                    <span class="chip solid tchip"><span class:acc={['node', 'write', 'mcp'].includes(chip.icon)}>{chip.glyph}</span>{chip.count}</span>
                  {/each}
                  {#if failed}<span class="chip solid tchip"><span class="crit">{ICON.failed}</span>{failed} failed</span>{/if}
                </span>
                <span class="m">{ms !== null ? formatSpan(ms) : ''}</span>
              </summary>
              <div class="calls">{@render runRows(tools, tnow)}</div>
            </details>
            {#if kept.length}
              <!-- What a folded run still shows: what failed, what is still
                   going, and each new file. Hidden once the run is open. -->
              <div class="calls kept">
                {#each kept as t (t.call.seq)}
                  {@render callLine(callRow(t, root, tnow), at(t.call.at_ms))}
                {/each}
              </div>
            {/if}
          {/if}
        {/if}
      {/each}
      {#each [...openChunks.values()] as chunk, i (i)}
        {#if chunk.kind === 'message'}
          <div class="r gutter"><span class="t"></span><span class="i"></span><div class="say live">{chunk.text}<span class="cursor">▍</span></div><span class="m"></span></div>
        {:else}
          <div class="r gutter"><span class="t"></span><span class="i dim">{ICON.thought_or_model}</span><div class="th live">{chunk.text}</div><span class="m"></span></div>
        {/if}
      {/each}
    </div>

    {#if jumps.length || spent > 0}
      <nav class="rail" aria-label="Outline">
        {#if spent > 0}
          <div class="callcard">
            <div class="head">Where {formatSpan(spent)} went</div>
            <div
              class="bar-time"
              role="img"
              aria-label={BUCKETS.filter((b) => totals[b] > 0)
                .map((b) => `${BUCKET[b][0]} ${formatSpan(totals[b])}`)
                .join(', ')}
            >
              {#each spans as s, k (k)}
                <span class="seg-{BUCKET[s.bucket][1]}" style="flex: {s.ms}" title="{BUCKET[s.bucket][0]} · {formatSpan(s.ms)}"></span>
              {/each}
            </div>
            <div class="legend">
              {#each BUCKETS as b (b)}
                {#if totals[b] > 0}
                  <span class={BUCKET[b][1]}>{ICON.dot}</span><span>{BUCKET[b][0]}</span><span>{formatSpan(totals[b])}</span>
                {/if}
              {/each}
            </div>
          </div>
        {/if}
        {#if jumps.length}
          <div class="callcard list">
            <div class="head">Outline</div>
            {#each jumps as j, k (k)}
              <a href="#{j.target}" onclick={(ev) => jump(j.target, ev)}>
                <span class="t">{at(j.at_ms)}</span><span class="i {j.tone}">{j.glyph}</span><span class="x" class:ink={j.turn} title={j.text}>{j.text}</span>
              </a>
            {/each}
          </div>
        {/if}
      </nav>
    {/if}
  </div>

  {#if live}
    <div class="strip">
      <span class="chip solid tchip"><span class="acc spin">{ICON.ring_or_spinner}</span>turn {live.turn} · running {formatElapsed(live.ms)}</span>
      {#each live.chips as chip (chip.icon)}
        <span class="chip solid tchip"><span class:acc={['node', 'write', 'mcp'].includes(chip.icon)}>{chip.glyph}</span>{chip.count}</span>
      {/each}
      {#if live.asks}<span class="chip solid tchip"><span class="wait">{ICON.ask}</span>{live.asks} waiting on you</span>{/if}
    </div>
  {/if}
</div>

<style>
  .transcript {
    display: flex;
    flex-direction: column;
    gap: 10px;
    flex: 1;
    min-height: 200px;
    min-width: 0;
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    align-items: center;
    justify-content: space-between;
  }
  .keys {
    display: flex;
    gap: 14px;
    align-items: center;
    font: 11.5px/1 var(--mono);
    color: var(--dim);
  }
  .body-wrap {
    display: flex;
    gap: 16px;
    align-items: flex-start;
    flex: 1;
    min-height: 0;
  }
  .log {
    font: 12.5px/1.6 var(--mono);
    color: var(--ink2);
    display: flex;
    flex-direction: column;
    background: var(--s1);
    border-radius: 4px;
    padding: 10px 18px 20px 10px;
    overflow-y: auto;
    flex: 1;
    min-width: 0;
    min-height: 200px;
    align-self: stretch;
  }

  /* One row: time, icon, content, meta. */
  /* @tracon/ui's .gutter: time | icon | content | meta. */
  .r {
    --gutter-lead: 58px;
    --gutter-icon: 20px;
    align-items: baseline;
    padding: 2px 0;
  }
  .t {
    font: 11px/1.6 var(--mono);
    color: var(--dim);
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .i {
    font: 14px/1.3 var(--mono);
    color: var(--dim);
    text-align: center;
  }
  .c {
    color: var(--ink2);
    overflow-wrap: anywhere;
    min-width: 0;
  }
  .m {
    font: 11.5px/1.6 var(--mono);
    color: var(--dim);
    white-space: nowrap;
  }
  .b,
  .ink {
    color: var(--ink);
  }
  .op,
  .dim,
  .sys {
    color: var(--dim);
  }
  .ok {
    color: var(--ok);
  }
  .wait {
    color: var(--wait);
  }
  .crit {
    color: var(--crit);
  }
  .acc {
    color: var(--acc);
  }
  .mark {
    color: var(--ink2);
  }
  .ms {
    border-radius: 4px;
    padding: 5px 0;
  }
  .ask {
    padding: 6px 0;
    margin: 2px 0;
  }

  /* The agent's own words, in the sans face. */
  .say,
  .rep,
  .th {
    font: 14.5px/1.5 var(--sans);
    color: var(--ink);
    max-width: 74ch;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .rep {
    font-size: 15px;
    line-height: 1.55;
  }
  .report {
    padding-top: 8px;
  }
  .th {
    font-size: 14px;
    font-style: italic;
    color: var(--dim);
    white-space: pre-wrap;
  }
  .say.live {
    white-space: pre-wrap;
  }
  .you .say {
    color: var(--ink);
  }
  .qmeta {
    font: 12px/1.6 var(--mono);
    color: var(--dim);
  }
  .qmeta.wait {
    color: var(--wait);
  }
  .md > :global(:first-child) {
    margin-top: 0;
  }
  .md > :global(:last-child) {
    margin-bottom: 0;
  }
  .md :global(p),
  .md :global(ul),
  .md :global(ol),
  .md :global(blockquote),
  .md :global(pre),
  .md :global(table) {
    margin: 4px 0 8px;
  }
  .md :global(ul),
  .md :global(ol) {
    padding-left: 20px;
  }
  .md :global(h1),
  .md :global(h2),
  .md :global(h3),
  .md :global(h4) {
    font-size: 1em;
    font-weight: 600;
    margin: 10px 0 4px;
  }
  .md :global(h1),
  .md :global(h2) {
    font-size: 1.08em;
  }
  .md :global(code) {
    font: 12.5px var(--mono);
    background: var(--s2);
    border-radius: 3px;
    padding: 0 4px;
  }
  .md :global(pre) {
    background: var(--s2);
    border-radius: 4px;
    padding: 8px 10px;
    overflow-x: auto;
  }
  .md :global(pre code) {
    background: none;
    padding: 0;
    overflow-wrap: normal;
  }
  /* A wide table scrolls on its own rather than widening the log. */
  .md :global(table) {
    display: block;
    max-width: 100%;
    overflow-x: auto;
    overflow-wrap: normal;
    border-collapse: collapse;
  }
  .md :global(th),
  .md :global(td) {
    border: 1px solid var(--rule);
    padding: 2px 8px;
    text-align: left;
  }
  .md :global(blockquote) {
    border-left: 2px solid var(--rule);
    padding-left: 1.5ch;
    color: var(--ink2);
  }
  .md :global(hr) {
    border: 0;
    border-top: 1px solid var(--rule);
  }
  .md :global(a) {
    color: var(--acc);
  }
  .md :global(.no-fetch) {
    color: var(--dim);
  }

  /* Turn headers: @tracon/ui's pill header, a step denser, with the turn's
     chips where a lane has its hint. */
  .log :global(.tr-sec.turn) {
    flex-wrap: wrap;
    gap: 8px 12px;
    margin: 22px 0 8px;
  }
  .log :global(.tr-sec.turn:first-child) {
    margin-top: 8px;
  }
  .log :global(.turn > .tr-pill) {
    font: 700 12px/1.8 var(--mono);
    background: var(--s3);
    padding: 0 9px;
    border-radius: 3px;
  }
  .log :global(.turn > .tr-rule) {
    min-width: 24px;
  }
  .log :global(.turn > .tr-acts) {
    display: contents;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: baseline;
  }
  /* @tracon/ui's solid chip, a size up. */
  .chip.tchip {
    gap: 6px;
    align-items: baseline;
    padding: 0 7px;
    border-radius: 3px;
    font: 11.5px/1.7 var(--mono);
  }

  /* A long quiet. */
  .gap {
    display: flex;
    align-items: center;
    gap: 12px;
    margin: 10px 0;
    font: 11.5px/1.6 var(--mono);
    color: var(--dim);
  }
  .earlier {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 4px 0 10px;
    font: 11.5px/1.6 var(--mono);
    color: var(--dim);
  }
  .earlier .ln {
    flex: 1;
    border-top: 1px dashed var(--rule);
  }
  .earlier button {
    font: inherit;
    color: var(--acc);
    background: none;
    border: 0;
    padding: 6px 4px;
    cursor: pointer;
  }
  .earlier button:hover {
    text-decoration: underline;
  }
  .gap.waiting {
    color: var(--wait);
  }
  .gap .ln {
    flex: 1;
    border-top: 1px dashed var(--rule);
  }

  /* Folds: a row that opens. */
  details > summary {
    list-style: none;
    cursor: pointer;
  }
  details > summary::-webkit-details-marker {
    display: none;
  }
  .chev::before {
    content: '\eab6';
    color: var(--dim);
  }
  details[open] > summary .chev::before {
    content: '\eab4';
  }
  .body {
    margin: 2px 0 6px 98px;
    padding: 6px 10px;
    border-radius: 4px;
    background: var(--bg);
    color: var(--dim);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font: 12px/1.55 var(--mono);
  }
  .body.md.th {
    white-space: normal;
  }
  .body.md {
    white-space: normal;
    font: 13.5px/1.5 var(--sans);
    color: var(--ink2);
  }
  .body.failures {
    color: var(--ink2);
    box-shadow: inset 2px 0 var(--crit);
  }
  .body .label {
    color: var(--dim);
    font-size: 11px;
  }
  .missing {
    margin: 0 0 10px;
    padding-left: 16px;
    color: var(--wait);
  }

  /* Calls. */
  .calls {
    display: flex;
    flex-direction: column;
  }
  .call > .out {
    margin: 2px 0 6px 98px;
    padding: 8px 10px;
    border-radius: 4px;
    background: var(--bg);
    color: var(--dim);
    font: 12px/1.55 var(--mono);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 24em;
    overflow-y: auto;
  }
  .call.reads > .calls {
    margin-left: 30px;
  }
  .err {
    display: block;
    color: var(--crit);
  }
  .tail {
    display: block;
    color: var(--dim);
    white-space: pre-wrap;
    font-size: 12px;
  }
  .subagent .c {
    color: var(--ink2);
  }
  .child {
    display: flex;
    flex-direction: column;
    margin-left: 88px;
    padding-left: 10px;
    border-left: 2px solid var(--rule);
  }
  .run[open] + .kept,
  .call[open] .err {
    display: none;
  }
  .checks {
    display: inline-flex;
    flex-wrap: wrap;
    gap: 2px 10px;
    margin-left: 6px;
  }
  .check {
    display: inline-flex;
    gap: 4px;
  }

  /* The outline beside the transcript; above it on a narrow screen. */
  .rail {
    flex: 0 0 250px;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 14px;
    position: sticky;
    top: 0;
  }
  .callcard {
    background: var(--s1);
    border-radius: 6px;
    padding: 14px;
  }
  .callcard.list {
    padding: 10px 8px;
    max-height: 60vh;
    overflow-y: auto;
  }
  .head {
    font: 600 12px/1 var(--sans);
    color: var(--ink2);
    margin-bottom: 10px;
  }
  .callcard.list .head {
    margin: 4px 6px 8px;
  }
  .bar-time {
    display: flex;
    gap: 2px;
    height: 10px;
  }
  .bar-time span {
    border-radius: 2px;
    min-width: 2px;
  }
  .seg-acc {
    background: var(--acc);
  }
  .seg-wait {
    background: var(--wait);
  }
  .seg-dim {
    background: var(--dim);
  }
  .legend {
    display: grid;
    grid-template-columns: auto 1fr auto;
    gap: 4px 8px;
    margin-top: 10px;
    font: 11.5px/1.5 var(--mono);
    color: var(--ink2);
  }
  .rail a {
    display: grid;
    grid-template-columns: 52px 18px minmax(0, 1fr);
    column-gap: 8px;
    align-items: baseline;
    text-decoration: none;
    color: var(--ink2);
    font: 12px/1.5 var(--mono);
    padding: 4px 6px;
    border-radius: 3px;
  }
  .rail a:hover {
    background: var(--s2);
    color: var(--ink);
  }
  .rail .t {
    font-size: 10.5px;
  }
  /* One line an entry, for scanning; the whole of it is on hover and in the log. */
  .rail .x {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .rail .i {
    font-size: 13px;
  }
  @media (max-width: 899px) {
    .body-wrap {
      flex-direction: column;
      align-items: stretch;
    }
    .rail {
      order: -1;
      flex: none;
      position: static;
    }
    .callcard.list {
      max-height: 14em;
    }
  }
  @media (max-width: 560px) {
    .r {
      --gutter-lead: 44px;
      --gutter-icon: 16px;
      column-gap: 6px;
    }
    .body,
    .call > .out {
      margin-left: 0;
    }
    .child {
      margin-left: 20px;
    }
  }

  /* The live strip under a running transcript. */
  .strip {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
    background: var(--s1);
    border-radius: 6px;
    padding: 8px 12px;
  }

  .cursor {
    color: var(--ink2);
    animation: blink 1s steps(1) infinite;
  }
  @keyframes blink {
    50% {
      opacity: 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .cursor {
      animation: none;
    }
  }
</style>
