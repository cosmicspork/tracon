<script lang="ts">
  import { tick } from 'svelte'
  import { Placeholder, SectionHeader } from '@tracon/ui/svelte'
  import Log from '../components/Log.svelte'
  import DecisionCard from '../components/DecisionCard.svelte'
  import SubagentRoster from '../components/SubagentRoster.svelte'
  import SessionPlan from '../components/SessionPlan.svelte'
  import ShownWork from '../components/ShownWork.svelte'
  import WorkLinksRow from '../components/WorkLinksRow.svelte'
  import { sessionActions } from '../lib/workLinks'
  import type { WorkLinks } from '../lib/types'
  import CoordinatorLane from '../components/CoordinatorLane.svelte'
  import Name from '../components/Name.svelte'
  import TransferExport from '../components/TransferExport.svelte'
  import { api } from '../lib/api'
  import { autogrow } from '../lib/autogrow'
  import { clock } from '../lib/clock.svelte'
  import { draftBox } from '../lib/draft'
  import { humanizeError } from '../lib/errors'
  import { errorText, isNotFound } from '../lib/load'
  import { exhaustionNote } from '../lib/exhaustion'
  import { providerCardHref, providerLabel } from '../lib/providers'
  import { budgetProblem, heldAtBudget, spent, suggestedBudget } from '../lib/budget'
  import { externalAgent, formatAge, formatBudget, formatDuration, formatTokens } from '../lib/format'
  import { usageNote as usageNoteFor } from '../lib/usage'
  import { filesSyncNote, logRoot } from '../lib/filesSync'
  import { repetitionHint } from '../lib/log'
  import { eventsOf, readOnlyReason, spendOf, spendWords, statusTone, stoppable, subagentsOf } from '../lib/subagents'
  import { addAttachments, ATTACH_ACCEPT, pastedName, sizeText, toUpload } from '../lib/attachments'
  import { askMode, compactOffered, compactionRunning, composerState, sessionControls } from '../lib/session-actions'
  import { httpsUrl } from '../lib/prefill'
  import { router } from '../lib/router.svelte'
  import { chipLabel, nodeById, unreachableReason } from '../lib/nodes'
  import { outOfMemory, roomierRuntimes, sessionRunsOn, tierName } from '../lib/runtimes'
  import { ICON } from '../lib/icons'
  import { meterShare, sessionIcon, sessionLabel, sessionTone } from '../lib/tone'
  import {
    isTerminal,
    type AlsoRead,
    type Askable,
    type CeilingInfo,
    type OperatorQuestion,
    type SessionExhaustion,
    type FilesSync,
    type SignInWait,
    type SetupRebuild,
    type SessionPlan as WrittenPlan,
    type SessionUsage,
    type ShownWork as ShownWorkItem,
  } from '../lib/types'
  import { store } from '../lib/store.svelte'
  import { surface } from '../lib/surface.svelte'

  let { id }: { id: string } = $props()

  let draft = $state('')
  /** Files to send with the next prompt, and why any the operator picked were left out. */
  let files = $state<File[]>([])
  let refusedFiles = $state<string[]>([])
  let picker = $state<HTMLInputElement | null>(null)
  function attach(added: File[]) {
    const next = addAttachments(files, added)
    files = next.files
    refusedFiles = next.refused
  }
  function unattach(i: number) {
    files = files.filter((_, at) => at !== i)
    refusedFiles = []
  }
  function onPick(e: Event) {
    const input = e.currentTarget as HTMLInputElement
    attach([...(input.files ?? [])])
    // The same file picked again after it was removed is a change too.
    input.value = ''
  }
  /** A screenshot pasted into the box is attached, not pasted as text. */
  function onPaste(e: ClipboardEvent) {
    const pasted = [...(e.clipboardData?.files ?? [])]
    if (pasted.length === 0) return
    e.preventDefault()
    const now = new Date()
    attach(
      pasted.map((f) =>
        f.type.startsWith('image/') && (!f.name || /^image\.\w+$/.test(f.name))
          ? new File([f], pastedName(f.type, now), { type: f.type })
          : f,
      ),
    )
  }
  /** Shown once, when text the operator typed elsewhere comes back from the node. */
  let restored = $state(false)
  let sending = $state(false)
  let error = $state<string | null>(null)
  let usage = $state<SessionUsage | null>(null)
  let filesSync = $state<FilesSync | null>(null)
  let ceiling = $state<CeilingInfo | null>(null)
  let exhaustion = $state<SessionExhaustion | null>(null)
  let signInWait = $state<SignInWait | null>(null)
  /** Its repository's setup being rebuilt, to carry it on in the new one. */
  let setupRebuild = $state<SetupRebuild | null>(null)
  const REBUILD_STEP: Record<string, string> = {
    image: 'building the image',
    prepare: 'preparing',
    restart: 'starting the new session',
  }
  const exhausted = $derived(exhaustionNote(exhaustion))
  // The box's timing rules live in lib/draft; the component only holds the text.
  const box = draftBox((text) => api.saveDraft(id, text).catch(() => {}))

  const session = $derived(store.sessions.get(id))
  /** Paused by an exhausted provider and left for the operator: the banner carries Resume. */
  const held = $derived(session?.state === 'paused' && exhaustion?.outcome === 'held')
  /** Held at its token budget: the banner carries the raise, and Resume alone would be refused. */
  const atBudget = $derived(session ? heldAtBudget(session) : false)
  const controls = $derived(session ? sessionControls(session, held || atBudget) : null)
  const waiting = $derived(store.waitingFor(id))
  // A coordinator's sessions' share of the budget they share, from its lane.
  let sessionsShared = $state<{ held: number; budget: number | null } | null>(null)
  const busy = $derived(session?.turn_active === 1)
  const owner = $derived(session ? nodeById(store.nodes, session.node_id) : undefined)
  // Where it executes, beside the node that supervises it; absent until placed.
  const runsOn = $derived(session ? sessionRunsOn(session, store.nodes) : null)
  const remote = $derived(owner !== undefined && !owner.is_self)
  // The head is the session's row: toned as the list tones it.
  const headTone = $derived(session ? sessionTone(session) : 'none')
  const budgetShare = $derived(session && session.harness_id !== 'external' ? meterShare(spent(session), session.budget_tokens) : null)
  // A hint, deliberately not a banner state: the session is still running and
  // nothing has been decided for the operator.
  const repeating = $derived(repetitionHint(store.events))
  // The session's sub-agents as they stand, and the one shown alone, if any.
  const subagents = $derived(subagentsOf(store.events))
  let focus = $state<string | null>(null)
  const focusedAgent = $derived(focus ? (subagents.find((s) => s.id === focus) ?? null) : null)
  let agentText = $state('')
  let agentBusy = $state(false)
  let agentError = $state<string | null>(null)
  async function sendToAgent(sub: string) {
    agentBusy = true
    agentError = null
    try {
      await api.subagentMessage(id, sub, agentText.trim())
      agentText = ''
    } catch (e) {
      agentError = errorText(e)
    } finally {
      agentBusy = false
    }
  }
  async function stopAgent(sub: string) {
    agentBusy = true
    agentError = null
    try {
      await api.subagentStop(id, sub)
    } catch (e) {
      agentError = errorText(e)
    } finally {
      agentBusy = false
    }
  }
  const followLooks = $derived(store.events.filter((e) => e.kind === 'forge_follow').length)
  let questions = $state<OperatorQuestion[]>([])
  let shownWork = $state<ShownWorkItem[]>([])
  /** The plan it wrote, for a plan session. */
  let plan = $state<WrittenPlan | null>(null)
  let publications = $state<{ review_id: string; url: string }[]>([])
  /** The other repositories it has beside its own, read-only. */
  let alsoRead = $state<AlsoRead[]>([])
  /** Why the session's own read failed, while the list has not shown it either. */
  let readError = $state<{ missing: boolean; text: string } | null>(null)
  async function refreshQuestions() {
    let result
    try {
      result = await api.session(id)
    } catch (e) {
      readError = { missing: isNotFound(e), text: errorText(e) }
      throw e
    }
    readError = null
    questions = result.questions
    usage = result.usage
    filesSync = result.files_sync ?? null
    ceiling = result.ceiling
    exhaustion = result.exhaustion ?? null
    signInWait = result.sign_in_wait ?? null
    setupRebuild = result.setup_rebuild ?? null
    shownWork = result.shown_work ?? []
    // Read every tick: kept as it is while unchanged, so its scroll holds.
    if (result.plan?.hash !== plan?.hash) plan = result.plan ?? null
    publications = result.publications ?? []
    alsoRead = result.also_read ?? []
  }

  const unreachable = $derived(session ? unreachableReason(store.nodes, store.mesh, session.node_id) : null)

  $effect(() => {
    void store.open(id)
    restored = false
    plan = null
    readError = null
    budgetInput = null
    editingBudget = false
    // The draft is asked for on its own: it is the one thing a reconnecting
    // client cannot reconstruct, and it should not wait on the rest.
    api
      .draft(id)
      .then((d) => {
        const text = box.restore(d.text)
        if (text !== null) {
          draft = text
          restored = true
        }
      })
      .catch(() => {})
    void refreshQuestions().catch(() => {})
    const timer = setInterval(() => void refreshQuestions().catch(() => {}), 2000)
    return () => {
      clearInterval(timer)
      box.dispose()
      store.close()
    }
  })

  // The senders whose messages this session refuses, read when one has
  // written to it.
  let muted = $state(new Set<string>())
  const messaged = $derived(store.events.some((e) => e.kind === 'session_message' && e.payload.direction === 'in'))
  $effect(() => {
    if (!messaged) return
    const at = id
    api
      .sessionMutes(at)
      .then((r) => {
        if (at === id) muted = new Set(r.mutes.map((m) => m.sender))
      })
      .catch(() => {})
  })
  async function mute(sender: string, label: string, on: boolean) {
    try {
      const r = await api.muteSender(id, sender, label || null, on)
      muted = new Set(r.mutes.map((m) => m.sender))
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    }
  }

  function onDraftInput() {
    // Typing means this box is the operator's now: a late fetch must not
    // overwrite what they are writing.
    restored = false
    box.typed(draft)
  }

  // Whether a session that ended or was suspended can be asked again in its
  // own conversation, read again whenever its state moves, and again shortly
  // while what refuses it is passing on its own (its harness still stopping).
  let askable = $state<Askable | null>(null)
  // Whose answer `askable` is, so another session's never decides this one's box.
  let askableFor = $state('')
  let askRetry = $state(0)
  const askStamp = $derived(session ? `${id}:${session.state}:${askRetry}` : '')
  $effect(() => {
    if (!askStamp) return
    let current = true
    let again: ReturnType<typeof setTimeout> | undefined
    const asked = id
    api
      .askable(asked)
      .then((a) => {
        if (!current) return
        askable = a
        askableFor = asked
        if (!a.restorable && a.retry) again = setTimeout(() => askRetry++, 2000)
      })
      .catch(() => {
        if (current) askable = null
      })
    return () => {
      current = false
      clearTimeout(again)
    }
  })
  const askableHere = $derived(askableFor === id ? askable : null)
  const ask = $derived(session ? askMode(session, askableHere) : ({ kind: 'none' } as const))
  const canCompact = $derived(session ? compactOffered(session, askableHere) : false)
  let compacting = $state(false)
  /** The session and last event seq when Compact was accepted: the button
   *  stays disabled until that compaction's turn ends, not just until the
   *  node takes the request. */
  let compactAsked = $state<{ id: string; since: number } | null>(null)
  const compactRunning = $derived(compactAsked?.id === id && compactionRunning(store.events, compactAsked.since))
  async function compact() {
    if (compacting || compactRunning) return
    compacting = true
    error = null
    const since = store.events.at(-1)?.seq ?? 0
    try {
      await api.compact(id)
      compactAsked = { id, since }
    } catch (err) {
      error = err instanceof Error ? err.message : String(err)
    } finally {
      compacting = false
    }
  }
  /** Today's Continue, for an ended session whose conversation cannot be restored;
   * `executeOn` carries it on in another of the node's runtimes. */
  async function continueInstead(executeOn?: string) {
    if (continuing) return
    continuing = true
    error = null
    try {
      const next = await api.continueSession(id, { execute_on: executeOn })
      await store.refetch()
      router.go(`/sessions/${next.id}`)
    } catch (err) {
      error = err instanceof Error ? err.message : String(err)
    } finally {
      continuing = false
    }
  }

  async function send(e?: SubmitEvent) {
    e?.preventDefault()
    const text = draft.trim()
    if ((!text && files.length === 0) || sending) return
    sending = true
    error = null
    restored = false
    // Drop any pending draft save before the prompt clears it on the node; a
    // save firing mid-request would resurrect the sent text into the box.
    box.sent()
    try {
      // An ended or suspended session is asked again in its own
      // conversation; a live one takes the prompt as it is.
      const uploads = await Promise.all(files.map(toUpload))
      await (ask.kind === 'ask' ? api.ask(id, text, uploads) : api.prompt(id, text, uploads))
      draft = ''
      files = []
      refusedFiles = []
    } catch (err) {
      error = err instanceof Error ? err.message : String(err)
    } finally {
      sending = false
    }
  }

  const usageNote = $derived(usageNoteFor(usage))
  const syncNote = $derived(filesSyncNote(filesSync, clock.now, session?.turn_active === 1))

  let controlling = $state(false)
  let confirmingKill = $state(false)

  // The check that is running: the last check_started without a later
  // check_result for its last command, shown with elapsed time.
  const checkStarted = $derived.by(() => {
    const started = [...store.events].reverse().find((e) => e.kind === 'check_started')
    return started ?? null
  })
  const checkCommand = $derived.by(() => {
    const cmds = (checkStarted?.payload.commands as string[] | undefined) ?? []
    const done = store.events.filter((e) => e.kind === 'check_result' && checkStarted && e.seq > checkStarted.seq).length
    return cmds[done] ?? cmds.at(-1) ?? null
  })
  const checkElapsed = $derived(checkStarted ? formatAge(checkStarted.at_ms, clock.now) : '')
  // Where the checks wait for room: the last check_queued, while the session
  // says they are queued.
  const checkQueued = $derived.by(() => {
    if (session?.state !== 'queued_for_check') return null
    return [...store.events].reverse().find((e) => e.kind === 'check_queued') ?? null
  })
  // How many decisions a session held between turns, or put away by a node
  // that stopped under it, is waiting on: what its latest state change named.
  const waitingOn = $derived.by(() => {
    const last = [...store.events].reverse().find((e) => e.kind === 'state')
    const on = last?.payload.waiting_on
    return last?.payload.state === session?.state && Array.isArray(on) ? on.length : 0
  })
  // Put away because nobody started it by hand, rather than by a node stopping.
  const unattended = $derived(!!session?.started_by && session.started_by !== 'operator')

  async function stop() {
    // Immediate in the browser; confirmed on the phone, where a stray thumb is
    // likely and the session is someone's work in progress.
    if (surface.phone && !confirmingKill) {
      confirmingKill = true
      return
    }
    confirmingKill = false
    error = null
    try {
      await api.stop(id)
    } catch (err) {
      error = err instanceof Error ? err.message : String(err)
    }
  }

  const channelStopped = $derived(
    store.channels.find((c) => c.name === session?.channel)?.bindings?.external_stopped === true,
  )

  async function allowExternal() {
    if (controlling || !session) return
    controlling = true
    error = null
    try {
      await api.externalStart(session.channel)
      await store.refetch()
    } catch (err) {
      error = err instanceof Error ? err.message : String(err)
    } finally {
      controlling = false
    }
  }

  // A session's work is carried on once, from its workspace: Continue after
  // it failed, was stopped or cut off, Execute after a plan it wrote. Once it
  // has been, link to the session that carries it on.
  /** The page its work came from; a mirrored row is another node's word, so it is checked here too. */
  const cameFrom = $derived(session?.origin ? httpsUrl(session.origin) : null)
  const continuedAs = $derived(
    [...store.sessions.values()].find((s) => s.continued_from === id),
  )
  // Sessions forked from this one, oldest first: each started on a branch of
  // its own from this one's, which carried on.
  const forks = $derived(
    [...store.sessions.values()].filter((s) => s.forked_from === id).sort((a, b) => a.created_ms - b.created_ms),
  )
  let continuing = $state(false)
  /** Why Continue, Execute or End was refused, said beside them. */
  let actError = $state<string | null>(null)
  /** Continue, or Execute after a written plan: the node carries the work on
   *  from this session's workspace, and executes the plan when there is one. */
  async function carryOn() {
    if (continuing) return
    continuing = true
    actError = null
    try {
      const next = await api.continueSession(id)
      await store.refetch()
      router.go(`/sessions/${next.id}`)
    } catch (err) {
      actError = err instanceof Error ? err.message : String(err)
    } finally {
      continuing = false
    }
  }
  // What the work is linked to, read by the links row; the actions are
  // chosen by state from the session and that read.
  let links = $state<WorkLinks | null>(null)
  // A successor the session list knows of counts too: the links read can lag it.
  const acts = $derived(
    session && !continuedAs ? sessionActions(session, links) : { execute: false, continue: false, end: false },
  )
  /** Its plan is on the page with Execute and End beneath it, rather than in the header. */
  const planShown = $derived(plan !== null && acts.execute)
  /** End the work: close its task, or put a plain session away. */
  async function endWork() {
    if (continuing) return
    continuing = true
    actError = null
    try {
      if (links?.task && links.task.state !== 'closed') await api.closeTask(links.task.id)
      else await api.archiveSession(id)
      await store.refetch()
      links = await api.sessionLinks(id).catch(() => links)
    } catch (err) {
      actError = err instanceof Error ? err.message : String(err)
    } finally {
      continuing = false
    }
  }

  // The raise box: what the operator typed, else the suggestion. Opened from
  // the header's budget on a session that is not held at it.
  let budgetInput = $state<number | null>(null)
  let editingBudget = $state(false)
  let raising = $state(false)
  const budgetValue = $derived(budgetInput ?? (session ? suggestedBudget(session) : 0))
  const budgetOpen = $derived(
    atBudget || (editingBudget && session !== undefined && !isTerminal(session.state) && session.harness_id !== 'external'),
  )
  async function raiseBudget(e?: SubmitEvent) {
    e?.preventDefault()
    if (!session || raising) return
    const problem = budgetProblem(budgetValue, spent(session))
    if (problem) {
      error = `the budget must be ${problem}`
      return
    }
    raising = true
    error = null
    try {
      await api.setBudget(id, budgetValue)
      budgetInput = null
      editingBudget = false
    } catch (err) {
      error = err instanceof Error ? err.message : String(err)
    } finally {
      raising = false
    }
  }

  async function control(action: 'pause' | 'resume') {
    if (controlling) return
    controlling = true
    error = null
    try {
      await (action === 'pause' ? api.pause(id) : api.resume(id))
    } catch (err) {
      error = err instanceof Error ? err.message : String(err)
    } finally {
      controlling = false
    }
  }

  const inputReason = $derived.by(() => {
    if (!session) return 'loading'
    // The operator is already talking to this one, in its own terminal.
    if (session.harness_id === 'external') return 'a harness you run yourself'
    if (ask.kind === 'ask') return null
    if (isTerminal(session.state)) return `session ${session.state.replace('_', ' ')}`
    if (atBudget) return 'held at its token budget; raise it to carry on'
    if (session.state === 'paused') return 'paused'
    if (session.state === 'suspended') return 'suspended; continue it to carry on'
    if (session.state === 'starting') return 'starting'
    if (session.state === 'waiting_on_check') return `running ${checkCommand ?? 'the checks'}`
    if (session.state === 'queued_for_check') return 'its checks are queued for room'
    if (busy) return 'a turn is running'
    if (session.budget_tokens > 0 && spent(session) >= session.budget_tokens) return 'over budget'
    return null
  })
  // A prompt to an unreachable owner is queued on this node and sent when it
  // returns; the box stays open and says so.
  // A turn or the checks running: the node holds a prompt for the agent
  // rather than refusing it.
  const composer = $derived(
    composerState(inputReason, busy || session?.state === 'waiting_on_check' || session?.state === 'queued_for_check'),
  )
  const placeholder = $derived(
    unreachable !== null
      ? `${unreachable} — the prompt is sent when it returns`
      : ask.kind === 'ask'
        ? 'Ask it. Its harness starts again in its own conversation, on its workspace.'
        : composer.placeholder,
  )
</script>

{#snippet executeAction()}
  {#if acts.execute}
    <button class="btn p" onclick={() => void carryOn()} disabled={continuing || unreachable !== null}
      title="start an execute session on the plan this one wrote, in its workspace">Execute</button
    >
  {/if}
{/snippet}

{#snippet endAction()}
  {#if acts.end}
    <button class="lnk" onclick={() => void endWork()} disabled={continuing || unreachable !== null}
      title={links?.task ? 'close the task' : 'put this work away'}>End</button
    >
  {/if}
{/snippet}

{#if !session && readError?.missing}
  <div class="banner crit">not found <b>· no session <Name kind="session" {id} /></b> <a class="lnk" href="/sessions">All sessions</a></div>
{:else if !session && readError}
  <div class="banner crit" role="alert">Could not load this session <b>· {readError.text} · trying again</b></div>
{:else if !session}
  <Placeholder shape="detail" what="the session" />
{:else}
  <a class="lnk back" href="/">‹ Queue</a>
  <header class="qrow gutter tone-{headTone} shead sess">
    {#if isTerminal(session.state)}
      <span class="age" title="ended {new Date(session.updated_ms).toLocaleString()}">ran {formatDuration(session.updated_ms - session.created_ms)}</span>
    {:else}
      <span class="age" title="started {new Date(session.created_ms).toLocaleString()}">{formatAge(session.created_ms, clock.now)}</span>
    {/if}
    <span class="gi" aria-hidden="true">{sessionIcon(session)}</span>
    <div>
      <div class="ti"><em>{sessionLabel(session)}</em>{#if session.branch}<span class="br">{session.branch}</span>{/if}</div>
      <div class="qrow-meta">
        <span><Name kind="session" id={session.id} renamable /></span>
        <!-- The harness and its protocol are the node's business: on hover only. -->
        <span
          class="model"
          title={session.harness_found
            ? `${session.harness_agent ?? session.harness_id} ${session.harness_found} · ${session.harness_protocol}`
            : undefined}
          ><span class="i" aria-hidden="true">{ICON.thought_or_model}</span>{#if session.harness_id === 'external'}{['External agent', externalAgent(session.harness_session_id, session.harness_agent)].filter(Boolean).join(' · ')}{:else}<code>{session.model}</code>{/if}</span
        >
        <span class="chip">{session.phase}</span>
        <span class="chip" class:self={owner?.is_self} class:off={unreachable !== null}
          >{chipLabel(store.nodes, session.node_id)}{unreachable !== null && owner?.last_seen_ms
            ? ` · last seen ${formatAge(owner.last_seen_ms, clock.now)}`
            : ''}</span
        >
        {#if runsOn}<span class="chip" title="where it executes{session.runs_on_tier ? ` · ${tierName(session.runs_on_tier)}` : ''}"><span aria-hidden="true">{ICON.runner}</span> {runsOn}</span>{/if}
        {#if alsoRead.length}
          <span
            class="chip"
            title={alsoRead
              .map((r) => `/repos/${r.name} · ${r.repository}${r.reference ? ` at ${r.reference}` : ''}${r.commit_sha ? ` (${r.commit_sha.slice(0, 7)})` : ''}`)
              .join('\n')}>also reads {alsoRead.map((r) => r.name).join(', ')}</span
          >
        {/if}
        {#if session.harness_id === 'external'}
          <span title="The external host and its repository stay outside Tracon's supervision.">brokered external attachment</span>
        {/if}
      </div>
    </div>
    <span class="side">
      {#if !planShown}{@render executeAction()}{/if}
      {#if acts.continue}
        <button class="btn p" onclick={() => void carryOn()} disabled={continuing || unreachable !== null}
          title="carry the work on from this session's workspace; type a new direction once it runs">Continue</button
        >
      {/if}
      {#if !planShown}{@render endAction()}{/if}
      {#if canCompact || compactRunning}
        <button
          class="lnk"
          onclick={() => void compact()}
          disabled={unreachable !== null || compacting || compactRunning || busy}
          title={isTerminal(session.state) || session.state === 'suspended'
            ? 'start its harness again in its own conversation and compact it, so asking it costs less'
            : "shrink its conversation with the harness's own compaction"}>Compact</button
        >
      {/if}
      {#if controls?.resume}
        <button class="lnk" onclick={() => void control('resume')} disabled={unreachable !== null || controlling}
          >{session.harness_id === 'external' ? 'Resume broker access' : 'Resume'}</button
        >
      {:else if controls?.pause}
        <button class="lnk" onclick={() => void control('pause')} disabled={unreachable !== null || controlling}
          >{session.harness_id === 'external' ? 'Pause broker access' : 'Pause'}</button
        >
      {/if}
      {#if controls?.stop}
        <button class="lnk d" onclick={stop} disabled={unreachable !== null}
          >{confirmingKill
            ? 'Stop — tap again'
            : session.harness_id === 'external'
              ? `Stop broker access on ${session.channel}`
              : session.phase === 'coordinator'
                ? 'Stop it and its sessions'
                : session.state === 'suspended'
                  ? 'End'
                  : 'Stop'}</button
        >
        {#if confirmingKill}
          <button class="lnk" onclick={() => (confirmingKill = false)}>Cancel</button>
        {/if}
      {/if}
    </span>
    <div class="facts">
      {#if session.harness_id === 'external'}
        <span class="fig dim" title="External-agent model use happens outside Tracon's metered runtime.">usage outside Tracon · unknown</span>
      {:else}
        {#if isTerminal(session.state) || atBudget}
          <span class="fig">{#if budgetShare !== null}<span class="meter-bar" style:--meter-fill="{budgetShare}%" aria-hidden="true"><i></i></span>{/if}{formatBudget(spent(session), session.budget_tokens)} tok</span>
        {:else}
          <button
            class="fig budget-fig"
            type="button"
            onclick={() => (editingBudget = !editingBudget)}
            disabled={unreachable !== null || remote}
            title={remote ? 'the budget is changed on the node that runs the session' : 'change the token budget'}
            >{#if budgetShare !== null}<span class="meter-bar" style:--meter-fill="{budgetShare}%" aria-hidden="true"><i></i></span>{/if}<span>{formatBudget(spent(session), session.budget_tokens)} tok</span></button
          >
        {/if}
        {#if session.context_used != null && session.context_size != null}
          <span class="fig" title="context window"><span class="meter-bar" style:--meter-fill="{meterShare(session.context_used, session.context_size) ?? 0}%" aria-hidden="true"><i></i></span>ctx {formatTokens(session.context_used)}/{formatTokens(session.context_size)}</span>
        {/if}
        {#if session.cost_usd != null}
          <span class="fig" title="Model cost, as the harness reported it">${session.cost_usd.toFixed(2)}</span>
        {/if}
        {#if usageNote}
          <span class="fig dim" class:unsure={usageNote.warn} title={usageNote.title}>{usageNote.text}</span>
        {/if}
        {#if sessionsShared}
          <span class="fig" title="what its sessions hold of the budget they share: what ended ones spent, and a running one's budget"
            >sessions {sessionsShared.budget ? formatBudget(sessionsShared.held, sessionsShared.budget) : `${formatTokens(sessionsShared.held)} · channel limit`} tok</span
          >
        {/if}
      {/if}
      {#if syncNote}
        <span class="fig files-sync" class:stale={syncNote.warn} title={syncNote.title}>{syncNote.text}</span>
      {/if}
      {#if session.manifest_digest}
        <span class="fig dim" title="Launch manifest: skills, instructions and agents"><Name kind="manifest" id={session.manifest_digest} /></span>
      {/if}
    </div>
  </header>

  {#if session.phase === 'coordinator'}
    <CoordinatorLane {id} stamp={`${session.state}:${session.turn_active}`} bind:shared={sessionsShared} />
  {/if}
  {#if actError}
    <div class="banner crit" role="alert">refused <b>· {actError}</b></div>
  {/if}

  <!-- Everything linked to the work under the title: its task, plan,
       sessions, review, request and branch. Read again with each look at the
       request, since a merge moves no state here. -->
  <WorkLinksRow sessionId={id} stamp={`${session.state}:${publications.length}:${followLooks}`} bind:links />

  {#if plan}
    {#if planShown}
      <SessionPlan {plan}>
        {#snippet actions()}
          {@render executeAction()}
          {@render endAction()}
        {/snippet}
      </SessionPlan>
    {:else}
      <SessionPlan {plan} />
    {/if}
  {/if}

  {#if session.legacy_ms}
    <div class="banner dim">
      archived · ran <code>{session.harness_id} {session.harness_version}</code>, a harness this
      node no longer has
      <b
        >· readable, never launchable again · its workspace is kept; start a new session to carry the work
        on</b
      >
    </div>
  {/if}
  {#each publications as p (p.review_id)}
    <div class="banner ok">
      published <a class="lnk" href={p.url} target="_blank" rel="noreferrer">{p.url}</a>
      <b>· from review <Name kind="review" id={p.review_id} href="/reviews/{p.review_id}" class="lnk" /></b>
    </div>
  {/each}
  {#if cameFrom}
    <div class="banner dim">
      came from <a class="lnk" href={cameFrom} target="_blank" rel="noopener noreferrer">{cameFrom}</a>
    </div>
  {/if}
  {#if session.continued_from}
    <div class="banner dim">
      continues <Name kind="session" id={session.continued_from} href="/sessions/{session.continued_from}" class="lnk" />
      <b>· workspace inherited</b>
    </div>
  {/if}
  {#if session.forked_from}
    <div class="banner dim">
      forked from <Name kind="session" id={session.forked_from} href="/sessions/{session.forked_from}" class="lnk" />
      <b>· on a branch of its own; that session carries on</b>
    </div>
  {/if}
  {#if forks.length}
    <div class="banner dim">
      {forks.length === 1 ? 'fork' : 'forks'}
      {#each forks as fork, i (fork.id)}{#if i}, {/if}<Name kind="session" id={fork.id} href="/sessions/{fork.id}" class="lnk" /> <b>on {fork.branch}</b>{/each}
    </div>
  {/if}

  {#if session.harness_id === 'external' && isTerminal(session.state) && channelStopped}
    <div class="banner dim">
      broker access stopped on {session.channel} <b>· every external agent on it is refused until started again</b>
      <button class="lnk" onclick={allowExternal} disabled={controlling}>Start broker access</button>
    </div>
  {/if}
  {#if session.harness_id === 'external' && session.state !== 'paused' && !isTerminal(session.state)}
    <div class="banner dim">external agent attached <b>· its host process, repository, prompts, and model usage stay outside Tracon; these controls only fence broker access</b></div>
  {/if}

  {#if setupRebuild && !isTerminal(session.state)}
    <div class="banner dim" data-testid="setup-rebuild">
      rebuilding its setup <b
        >· {REBUILD_STEP[setupRebuild.step] ?? setupRebuild.step} · {formatDuration(clock.now - setupRebuild.step_started_ms)}{setupRebuild.step_started_ms >
        setupRebuild.started_ms
          ? ` of ${formatDuration(clock.now - setupRebuild.started_ms)}`
          : ''} · the setup proposal was allowed with a restart; once it is
        rebuilt the work carries on in a new session on this workspace</b
      >
    </div>
  {/if}

  {#if session.state === 'killed_budget'}
    <div class="banner crit">
      killed at budget <b
        >· {formatTokens(spent(session))} of {formatTokens(session.budget_tokens)} tokens ·
        resume is a new session</b
      >
    </div>
  {:else if session.state === 'failed'}
    <div class="banner crit">failed <b>· {humanizeError(session.last_error) ?? 'the harness stopped without saying why'}</b></div>
  {:else if session.state === 'waiting_on_check'}
    <div class="banner dim">running <code>{checkCommand ?? 'checks'}</code> <b>· {checkElapsed} · input disabled until it finishes</b></div>
  {:else if session.state === 'queued_for_check'}
    <div class="banner dim">
      checks queued for room{checkQueued?.payload.position ? ` · ${checkQueued.payload.position} in line` : ''}
      <b
        >· {checkQueued?.payload.reason
          ? `the machine had no room: ${checkQueued.payload.reason}`
          : 'the node runs its checks one at a time while it is short of room'} · they run when their turn comes</b
      >
    </div>
  {:else if atBudget}
    <div class="banner">
      held at budget <b
        >· {formatTokens(spent(session))} of {formatTokens(session.budget_tokens)} tokens · its harness and
        context are kept; a higher budget lets it carry on</b
      >
      {@render budgetForm()}
    </div>
  {:else if session.state === 'paused' && signInWait}
    <div class="banner">
      waiting for a sign-in to {providerLabel(signInWait.provider)} <b
        >· its sign-in can no longer be renewed; it carries on by itself once a new one is here{signInWait.deadline_ms
          ? `, and ends if none is by ${new Date(signInWait.deadline_ms).toLocaleString()}`
          : ''}</b
      >
      <a class="lnk" href={providerCardHref(signInWait.node_id)}>Sign in again</a>
    </div>
  {:else if session.state === 'paused' && exhausted}
    <div class="banner dim">
      paused · {exhausted.title} <b>· {exhausted.detail}</b>
      {#if held}
        <button class="lnk" onclick={() => void control('resume')} disabled={unreachable !== null || controlling}>Resume</button>
      {/if}
    </div>
  {:else if session.state === 'paused'}
    <div class="banner dim">
      {session.harness_id === 'external' ? 'broker access paused' : 'paused'}
      <b>· {session.harness_id === 'external' ? 'the external host process continues; Tracon cannot control it' : 'new prompts, tools, and model requests are fenced until resume or stop'}</b>
    </div>
  {:else if session.state === 'waiting_on_you' && waitingOn > 0}
    <div class="banner dim">
      waiting on you <b
        >· it ended its turn on {waitingOn === 1 ? 'a decision' : `${waitingOn} decisions`} it asked you for; each comes
        back to it as its next prompt</b
      >
    </div>
  {:else if session.state === 'suspended'}
    <div class="banner dim">
      suspended <b
        >· {waitingOn > 0
          ? unattended
            ? 'nobody started it by hand, so it gave its sandbox back while it waited on you; once you have decided, it carries on as a new session'
            : 'the node stopped while it waited on you; once you have decided, it carries on as a new session'
          : 'its work is published and it went idle; container stopped, egress revoked, workspace kept'}</b
      >
      {#if continuedAs}
        continued as <Name kind="session" id={continuedAs.id} href="/sessions/{continuedAs.id}" class="lnk" />
      {/if}
    </div>
  {:else if session.end_reason === 'continued' && continuedAs}
    <div class="banner dim">
      continued <b>· its work carries on in</b>
      <Name kind="session" id={continuedAs.id} href="/sessions/{continuedAs.id}" class="lnk" />
    </div>
  {:else if session.end_reason === 'moved'}
    <div class="banner dim">
      moved to another node <b>· its open reviews stay here as they were; its workspace is kept until gc</b>
      {#if continuedAs}
        continues as <Name kind="session" id={continuedAs.id} href="/sessions/{continuedAs.id}" class="lnk" />
      {/if}
    </div>
  {:else if session.end_reason === 'node_restart'}
    <div class="banner dim">
      ended by a node restart <b>· you did not stop it; its workspace is kept</b>
      {#if continuedAs}
        continued as <Name kind="session" id={continuedAs.id} href="/sessions/{continuedAs.id}" class="lnk" />
      {/if}
    </div>
  {:else if session.end_reason === 'provider_exhausted'}
    <div class="banner dim">
      ended when {exhaustion?.provider ?? 'its provider'} was exhausted <b
        >· {exhaustion?.fallback ? `to carry on with ${exhaustion.fallback}` : 'its workspace is kept'}</b
      >
      {#if continuedAs}
        continued as <Name kind="session" id={continuedAs.id} href="/sessions/{continuedAs.id}" class="lnk" />
      {/if}
    </div>
  {:else if session.end_reason === 'harness_died'}
    <div class="banner crit">
      its harness died <b>· {session.last_error ?? 'it was not started again'} · its workspace is kept</b>
      {#if continuedAs}
        continued as <Name kind="session" id={continuedAs.id} href="/sessions/{continuedAs.id}" class="lnk" />
      {/if}
    </div>
  {:else if session.end_reason === 'item_close'}
    <div class="banner ok">ended at task close <b>· the task is closed{#if session.work_item_id}{' · '}<Name kind="task" id={session.work_item_id} href="/tasks/{session.work_item_id}" />{/if}</b></div>
  {:else if session.end_reason === 'merged'}
    <div class="banner ok">ended once its change merged{#if session.work_item_id} <b>· <Name kind="task" id={session.work_item_id} href="/tasks/{session.work_item_id}" /> is closed</b>{/if}</div>
  {:else if session.end_reason === 'change_landed'}
    <div class="banner ok">ended once its change landed <b>· every change it put up for review was merged or closed, and it waited on nothing</b></div>
  {:else if session.end_reason === 'phase_done'}
    <div class="banner ok">{session.phase === 'plan' ? 'plan written' : 'verdict given'} <b>· this {session.phase} session is done</b></div>
  {/if}
  {#if isTerminal(session.state) && !continuedAs && outOfMemory(session.last_error)}
    {@const roomier = roomierRuntimes(owner, session.runs_on)}
    <div class="banner dim">
      out of memory <b
        >· {roomier.length
          ? 'start it again on a runtime with more memory, or raise the limit the message names'
          : 'raise the limit the message names; its node offers no other runtime'}</b
      >
      {#each roomier as r (r.runtime)}
        <button class="lnk" onclick={() => void continueInstead(r.runtime)} disabled={continuing || unreachable !== null}
          >Start again on {r.label}</button
        >
      {/each}
    </div>
  {/if}
  {#if ask.kind === 'unrestorable' && !continuedAs}
    <div class="banner dim">
      its conversation can't be restored <b>· {ask.reason}</b>
    </div>
  {/if}
  {#if budgetOpen && !atBudget}
    <div class="banner dim">
      budget <b
        >· {session.budget_tokens > 0
          ? `${formatTokens(spent(session))} of ${formatTokens(session.budget_tokens)} tokens spent`
          : `${formatTokens(spent(session))} tokens spent · no budget`}</b
      >
      {@render budgetForm()}
    </div>
  {/if}
  <!-- Why a running session's turns are failing: the gateway refuses its model
       calls once the channel's counted spend crosses the ceiling. -->
  {#if ceiling?.state === 'at' && !isTerminal(session.state)}
    <div class="banner crit">
      {session.channel} is at its daily ceiling
      <b
        >· {formatTokens(ceiling.usage_today)} of {formatTokens(ceiling.ceiling ?? 0)} tokens{ceiling.unmetered_turns >
        0
          ? `, plus ${ceiling.unmetered_turns} unmetered`
          : ''} · model calls are refused until local midnight or a higher ceiling</b
      >
    </div>
  {/if}
  {#if repeating && !isTerminal(session.state) && session.state !== 'paused'}
    <div class="banner dim">{repeating} <b>· pause it yourself if it is stuck</b></div>
  {/if}
  {#if remote && unreachable !== null}
    <div class="banner dim">{unreachable} <b>· the log resumes when {owner?.name ?? 'it'} returns</b></div>
  {/if}

  {#if subagents.length}
    <SubagentRoster {session} {subagents} focused={focusedAgent?.id ?? null} onfocus={(sub) => (focus = sub)} />
  {/if}
  {#if focusedAgent}
    <!-- One sub-agent's own transcript, in the same log, with a way back. -->
    <div class="banner dim focus">
      <span
        ><b>{focusedAgent.name}</b> · {focusedAgent.agent_type} · {focusedAgent.model ?? 'its parent’s model'} ·
        <span class={statusTone(focusedAgent.status)}>{focusedAgent.status}</span> · {spendWords(spendOf(focusedAgent))}</span
      >
      <button class="lnk" type="button" onclick={() => (focus = null)}>back to the session</button>
    </div>
    {#if readOnlyReason(session.harness_id)}
      <p class="dim readonly">{readOnlyReason(session.harness_id)}</p>
    {:else if !isTerminal(session.state)}
      <!-- Word to this sub-agent alone: one at work reads it with its next
           result; an idle or parked one starts again on it. -->
      <form class="to-agent" onsubmit={(e) => { e.preventDefault(); void sendToAgent(focusedAgent.id) }}>
        <textarea rows="2" placeholder="Message {focusedAgent.name}" bind:value={agentText} disabled={agentBusy}></textarea>
        <div class="to-agent-actions">
          <button type="submit" disabled={agentBusy || !agentText.trim()}>Send to {focusedAgent.name}</button>
          {#if stoppable(focusedAgent)}
            <button type="button" class="lnk d" disabled={agentBusy} onclick={() => void stopAgent(focusedAgent.id)}>stop this sub-agent</button>
          {/if}
        </div>
        {#if agentError}<p class="crit">{agentError}</p>{/if}
      </form>
    {/if}
    {#key focusedAgent.id}
      <Log events={eventsOf(store.events, focusedAgent.id)} openChunks={new Map()} toolProgress={store.toolProgress} toolOutput={store.toolOutput} root={logRoot(session)} />
    {/key}
  {:else}
    <Log events={store.events} openChunks={store.openChunks} toolProgress={store.toolProgress} toolOutput={store.toolOutput} root={logRoot(session)} onfocus={(sub) => (focus = sub)} onmute={mute} {muted} />
  {/if}
  <section class="panels" aria-label="About this session">
    <SectionHeader variant="pill">about this session</SectionHeader>
    <ShownWork items={shownWork} />
    <TransferExport channel={session.channel} {session} />
  </section>

  {#each questions as question (question.id)}
    <DecisionCard thread={{ kind: 'question', question }} inline done={refreshQuestions} />
  {/each}

  {#each waiting as p (p.id)}
    <DecisionCard thread={{ kind: 'permission', permission: p }} inline />
  {/each}

  {#if error}
    <div class="banner crit">refused <b>· {error}</b></div>
  {/if}
  {#if isTerminal(session.state) && session.draft && ask.kind !== 'ask'}
    <div class="banner dim">unsent prompt retained <b>· copy it before starting another session</b><pre class="draft">{session.draft}</pre></div>
  {/if}

  {#if restored && (!isTerminal(session.state) || ask.kind === 'ask')}
    <div class="banner dim">draft restored <b>· the node kept what you typed; it was never sent</b></div>
  {/if}

  {#if !isTerminal(session.state) || ask.kind === 'ask'}
    <form class="prompt" onsubmit={send}>
      <textarea
        class="grow compact"
        bind:value={draft}
        use:autogrow={draft}
        oninput={onDraftInput}
        onpaste={onPaste}
        {placeholder}
        disabled={composer.disabled}
        onkeydown={(e) => {
          if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) void send()
        }}
      ></textarea>
      <!-- On a phone the picker offers the camera and the photo library too. -->
      <input class="filepick" type="file" multiple accept={ATTACH_ACCEPT} bind:this={picker} onchange={onPick} hidden />
      <button
        class="btn attach"
        type="button"
        title={remote ? 'attachments are staged by the node that runs the session' : 'attach a screenshot or a log'}
        aria-label="Attach files"
        disabled={composer.disabled || remote}
        onclick={() => picker?.click()}>Attach</button
      >
      <button
        class="btn p"
        type="submit"
        disabled={(inputReason !== null && !composer.queues) || (!draft.trim() && files.length === 0) || sending}
      >
        {ask.kind === 'ask' ? 'Ask' : composer.queues ? 'Queue' : 'Send'}
      </button>
    </form>
    {#if files.length || refusedFiles.length}
      <div class="files">
        {#each files as file, i (i)}
          <span class="att"
            >{file.name} · {sizeText(file.size)}<button type="button" class="lnk" aria-label="Remove {file.name}" onclick={() => unattach(i)}
              >×</button
            ></span
          >
        {/each}
        {#each refusedFiles as why (why)}<small class="crit">not attached · {why}</small>{/each}
      </div>
    {/if}
  {/if}
{/if}

{#snippet budgetForm()}
  <form class="budget" onsubmit={raiseBudget}>
    <input
      type="number"
      min="0"
      step="1"
      value={budgetValue}
      oninput={(e) => (budgetInput = e.currentTarget.valueAsNumber)}
      aria-label="New token budget, 0 for none"
    />
    <span
      >tokens{Number.isFinite(budgetValue)
        ? budgetValue > 0
          ? ` · ${formatTokens(budgetValue)}`
          : ' · no budget'
        : ''}</span
    >
    <button class="lnk" type="submit" disabled={raising || unreachable !== null || remote}
      >{atBudget ? 'Raise budget' : 'Set budget'}</button
    >
  </form>
{/snippet}

<style>
  .focus {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 12px;
    justify-content: space-between;
    align-items: baseline;
  }
  .focus .acc {
    color: var(--acc);
  }
  .focus .ok {
    color: var(--ok);
  }
  .focus .crit {
    color: var(--crit);
  }
  .focus .wait {
    color: var(--wait);
  }
  .to-agent {
    display: grid;
    gap: 6px;
    margin: 4px 0 12px;
  }
  .to-agent textarea {
    width: 100%;
    box-sizing: border-box;
    font: 13px var(--sans);
    padding: 8px 10px;
    border: 1px solid var(--rule);
    border-radius: 6px;
    background: var(--bg, transparent);
    color: var(--ink);
    resize: vertical;
  }
  .to-agent-actions {
    display: flex;
    gap: 14px;
    align-items: center;
  }
  .to-agent .crit {
    color: var(--crit);
    margin: 0;
    font-size: 12.5px;
  }
  .readonly {
    margin: 4px 0 10px;
    font-size: 12.5px;
    color: var(--dim);
  }
  /* The head is the session's own row (SessionRow's gutter): the state as
     the title, figures on a second line, what the work links to under it. */
  .panels {
    display: grid;
    gap: 6px;
    margin-top: 14px;
  }
  .back {
    font: 12.5px var(--sans);
    margin-bottom: -6px;
    align-self: flex-start;
  }
  .shead {
    padding: 12px 14px;
    row-gap: 8px;
  }
  .shead > .age {
    overflow: visible;
    text-overflow: clip;
  }
  .shead .ti {
    font: 500 15px/22px var(--sans);
    white-space: normal;
  }
  .shead .ti :global(.br) {
    font: 500 15px var(--mono);
  }
  .shead > .side {
    align-self: start;
    padding-top: 2px;
    gap: 16px;
    font: 13px var(--sans);
  }
  .shead .chip {
    font-size: 11.5px;
  }
  .facts {
    grid-column: 3 / -1;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 16px;
    font: 12px var(--mono);
    color: var(--ink2);
  }
  .fig {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    white-space: nowrap;
  }
  .budget-fig {
    background: none;
    border: 0;
    padding: 0;
    color: var(--ink);
    font: inherit;
    cursor: pointer;
  }
  .budget-fig:hover:not(:disabled) span {
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .budget-fig:disabled {
    cursor: default;
  }
  .fig.dim {
    color: var(--dim);
  }
  .facts .meter-bar {
    --meter-width: 56px;
  }
  /* Usage that did not reconcile, or could not be counted at all. Marked, not
     alarmed: the number is unknown, which is a thing to look at, not a fault. */
  .unsure {
    color: var(--wait);
  }
  /* The node's copy of the sandbox's work may be missing some of it. */
  .files-sync.stale {
    color: var(--crit);
  }
  @media (max-width: 700px) {
    .shead {
      grid-template-columns: 40px 18px minmax(0, 1fr);
      padding: 10px;
    }
    .shead > .side {
      grid-column: 3;
      margin-top: 2px;
    }
    .facts {
      grid-column: 1 / -1;
    }
    .fig {
      white-space: normal;
      overflow-wrap: anywhere;
    }
  }
  .prompt {
    display: flex;
    gap: 10px;
    align-items: flex-end;
  }
  textarea {
    flex: 1;
    background: var(--s1);
    border: 0;
    border-radius: 4px;
    color: var(--ink);
    font: 13.5px var(--sans);
    padding: 9px 11px;
  }
  .files {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 10px;
    margin-top: 6px;
    font: 12px var(--mono);
    color: var(--ink2);
    min-width: 0;
  }
  .files .att {
    display: inline-flex;
    gap: 6px;
    align-items: baseline;
    max-width: 100%;
    overflow-wrap: anywhere;
  }
  .files small {
    flex-basis: 100%;
  }
  .files small.crit {
    color: var(--crit);
  }
  /* Plainly not taking input: no resize grip, no text cursor. */
  textarea:disabled {
    color: var(--dim);
    background: transparent;
    outline: 1px dashed var(--rule);
    outline-offset: -1px;
    resize: none;
    cursor: not-allowed;
  }
  .budget {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 10px;
    align-items: baseline;
    margin-top: 6px;
    color: var(--ink2);
  }
  .budget input {
    width: 14ch;
    background: var(--s1);
    border: 0;
    border-radius: 4px;
    color: var(--ink);
    font: inherit;
    padding: 3px 6px;
  }
  /* Kept as typed, but wrapped: a long line would widen the page on a phone. */
  .draft {
    margin: 6px 0 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--ink);
    font: inherit;
  }
</style>
