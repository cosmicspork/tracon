// Turns the flat event log into what the session screen renders: consecutive
// tool calls fold into one group, and a permission request breaks the group so
// it sits at its true position. A group stays folded while a call in it runs:
// the running call is shown under the fold, so a run does not spring open and
// shut again with every call. Records
// the log shows nobody (a call the policy allowed, usage, a plan update) never
// break a run: every Claude Code call now carries a policy record, and letting
// those through left no two calls side by side.

import { nameOf, shortHash } from './names'
import { sizeText, stagedOf } from './attachments'
import { exhaustionNote } from './exhaustion'
import { formatBytes } from './data'
import { formatDuration, formatTokens } from './format'
import { toolName } from './nodetools'
import { retiredRuntime } from './runtimes'
import { subagentOf, type Subagent } from './subagents'
import type { Event, SessionExhaustion } from './types'

export interface ToolEntry {
  call: Event
  result?: Event
  progress?: string
  /// The end of what a running call has printed so far, when the stream
  /// carries it.
  tail?: string
  /// What the call did, from its policy record: the harness labels every call
  /// `other`, and the policy has already worked out read, edit or execute.
  kind?: string
  /// A subagent's own log, when this call spawned one: its calls, its asks
  /// and their answers, grouped as the session's are.
  children?: LogEntry[]
  /// The sub-agent this call started, as it last stood.
  subagent?: Subagent
  /// Each sub-agent of a batch this call started, with its own log. A
  /// harness whose sub-agent is named by its call (`subagent`) keeps its log
  /// in `children`.
  subagents?: { state: Subagent; children: LogEntry[] }[]
}

/// A record that says only that the policy let a call through. One the
/// policy would have asked about or refused (a harness that ran it without
/// asking) is not quiet: that is for the operator to see.
function quietAllow(e: Event): boolean {
  if (e.kind !== 'policy_allowed') return false
  const verdict = e.payload.policy
  return verdict === undefined || verdict === null || verdict === 'allow'
}

/// Kinds the log renders nothing for; they must not end a run either. A
/// `tool_decided` record is the session's audit of a call the log already
/// shows; the audit panel reads it. A `subagent` record is shown on the call
/// that started it.
export const SILENT = new Set(['usage', 'plan', 'tool_decided', 'subagent', 'harness_resume_point'])

export interface LogEntry {
  kind: 'leaf' | 'tools'
  event?: Event
  tools?: ToolEntry[]
}

/// The call a subagent's event was made under: its `parent`, or for a
/// result, which names no parent, the spawning call its id is made under
/// (`<parent>/<id>`).
function parentOf(e: Event): string | undefined {
  if (typeof e.payload.parent === 'string' && e.payload.parent) return e.payload.parent
  const id = e.ref_id ?? ''
  if (e.kind === 'tool_result' && id.includes('/')) return id.slice(0, id.lastIndexOf('/'))
  return undefined
}

/// The `context_compacting` events whose compaction is over: a
/// `context_compacted`, or the end of the turn it ran in, has followed. Only
/// one still running is shown; the line for its end says the rest.
function endedCompactions(events: Event[]): Set<Event> {
  const ended = new Set<Event>()
  let open: Event | undefined
  for (const e of events) {
    if (e.kind === 'context_compacting') open = e
    else if (open && (e.kind === 'context_compacted' || e.kind === 'turn_end' || e.kind === 'error')) {
      ended.add(open)
      open = undefined
    }
  }
  return ended
}

export function groupLog(
  events: Event[],
  progress: Map<string, string> = new Map(),
  tails: Map<string, string> = new Map(),
  /** The spawning call whose subagent's events these are, when they are. */
  within?: string,
): LogEntry[] {
  const out: LogEntry[] = []
  const openCalls = new Map<string, ToolEntry>()
  const calls = new Map<string, ToolEntry>()
  // A subagent's events, kept apart so they neither join nor break the
  // parent's runs, and grouped under the call that spawned it.
  const under = new Map<string, Event[]>()
  // Each sub-agent as it last stood, by the call that started it: shown on
  // that call, never as lines of their own.
  const standing = new Map<string, Subagent>()
  // Each sub-agent call's id, and the call that started its sub-agent.
  const childOf = new Map<string, string>()
  const ended = endedCompactions(events)

  for (const e of events) {
    if (ended.has(e)) continue
    if (e.kind === 'subagent') {
      const key = String(e.payload.id)
      const s = subagentOf(e, standing.get(key)?.started_ms)
      if (s) standing.set(s.id, s)
      continue
    }
    // A result names no parent; Claude Code's sub-agent calls have ids of
    // their own, so their results are known by the call they answer.
    const parent = parentOf(e) ?? (e.kind === 'tool_result' && e.ref_id ? childOf.get(e.ref_id) : undefined)
    if (parent && e.kind === 'tool_call' && e.ref_id) childOf.set(e.ref_id, parent)
    if (parent && parent !== within) {
      under.set(parent, [...(under.get(parent) ?? []), e])
      continue
    }
    if (e.kind === 'tool_call') {
      const entry: ToolEntry = { call: e, progress: progress.get(e.ref_id ?? ''), tail: tails.get(e.ref_id ?? '') }
      if (e.ref_id) calls.set(e.ref_id, entry)
      const last = out[out.length - 1]
      if (last?.kind === 'tools') {
        last.tools!.push(entry)
      } else {
        out.push({ kind: 'tools', tools: [entry] })
      }
      if (e.ref_id) openCalls.set(e.ref_id, entry)
      continue
    }
    if (e.kind === 'tool_result') {
      const open = e.ref_id ? openCalls.get(e.ref_id) : undefined
      if (open) {
        open.result = e
        if (e.ref_id) openCalls.delete(e.ref_id)
        continue
      }
      // A result with no visible call still deserves a place in the log.
      out.push({ kind: 'leaf', event: e })
      continue
    }
    if (quietAllow(e)) {
      // Lend its kind to the call it decided: by id when the record names
      // one, else the call just made, which the record always follows.
      const id = typeof e.payload.tool_call_id === 'string' ? e.payload.tool_call_id : undefined
      const last = out[out.length - 1]
      const entry = id ? openCalls.get(id) : last?.kind === 'tools' ? last.tools![last.tools!.length - 1] : undefined
      const kind = e.payload.kind
      if (entry && !entry.kind && typeof kind === 'string' && kind) entry.kind = kind
      continue
    }
    if (SILENT.has(e.kind)) continue
    // Everything else is a leaf and ends any run of tool calls, so the next
    // tool call starts a new group at its true position.
    out.push({ kind: 'leaf', event: e })
  }
  for (const s of standing.values()) {
    const entry = calls.get(s.parent)
    if (!entry) continue
    if (s.id === s.parent) {
      entry.subagent = s
      continue
    }
    // One of a batch: its log is its own, under its line.
    const children = under.get(s.id) ?? []
    under.delete(s.id)
    entry.subagents = [...(entry.subagents ?? []), { state: s, children: groupLog(children, progress, tails, s.id) }]
  }
  for (const [parent, children] of under) {
    const entry = calls.get(parent)
    if (entry) entry.children = groupLog(children, progress, tails, parent)
    // A subagent whose spawn is not in view still shows what it did.
    else out.push(...groupLog(children, progress, tails, parent))
  }
  return out
}

/// Where a message the operator queued mid-turn went: the node tool whose
/// result carried it to the agent, or the prompt that started the next turn.
export interface QueuedDelivery {
  via: 'tool' | 'prompt'
  tool?: string
  at_ms: number
}

/// Every queued message that has reached the agent, by its id.
export function queuedDeliveries(events: Event[]): Map<string, QueuedDelivery> {
  const out = new Map<string, QueuedDelivery>()
  const ids = (v: unknown) => (Array.isArray(v) ? v.filter((id): id is string => typeof id === 'string') : [])
  for (const e of events) {
    if (e.kind === 'prompt_delivered') {
      for (const id of ids(e.payload.message_ids)) out.set(id, { via: 'tool', tool: str(e.payload.tool), at_ms: e.at_ms })
    } else if (e.kind === 'user_prompt') {
      for (const id of ids(e.payload.queued)) out.set(id, { via: 'prompt', at_ms: e.at_ms })
    }
  }
  return out
}

/// What became of a queued message, for the line that shows it. `at` is the
/// delivery time as the screen shows times.
export function queuedStatus(delivery: QueuedDelivery | undefined, ended: boolean, at = ''): string {
  if (!delivery)
    return ended
      ? 'queued · never delivered: the session ended first'
      : 'queued · reaches the agent by the end of this turn'
  const where = delivery.via === 'tool' ? `in the ${delivery.tool || 'tool'} result` : 'as the next prompt'
  return ['delivered', where, at].filter(Boolean).join(' · ')
}

/// Both sides of a usage disagreement on one line: "usage disagrees · gateway
/// 10.0k · harness 12 · charged 10.0k". Never one number: the operator is the
/// one who can say which source is wrong, and they cannot do that from a
/// figure that has already picked a winner.
export function usageMismatchLine(payload: Record<string, unknown>): string {
  const gateway = numberAt(payload, 'gateway', 'tokens')
  const harness = numberAt(payload, 'harness', 'tokens')
  const charged = typeof payload.charged_tokens === 'number' ? payload.charged_tokens : gateway
  const said = harness === null ? 'harness reported nothing' : `harness ${formatTokens(harness)}`
  return `usage disagrees · gateway ${formatTokens(gateway ?? 0)} · ${said} · charged ${formatTokens(charged ?? 0)}`
}

/// "usage unmetered · 3 calls · the provider returned no usage" — a turn that
/// spent something nobody could count. Deliberately not phrased as zero.
export function usageUnmeteredLine(payload: Record<string, unknown>): string {
  const requests = numberAt(payload, 'gateway', 'requests') ?? 0
  return `usage unmetered · ${requests} model ${requests === 1 ? 'call' : 'calls'} · the provider returned no usage, so this turn's cost is unknown rather than zero`
}

function numberAt(payload: Record<string, unknown>, group: string, field: string): number | null {
  const inner = payload[group]
  if (typeof inner !== 'object' || inner === null) return null
  const value = (inner as Record<string, unknown>)[field]
  return typeof value === 'number' ? value : null
}

/// "anthropic answered 429 · Error · harness retrying · attempt 2" — one line
/// for a provider refusal the harness is still retrying through. The session
/// stays running, so this reads as progress being made on the operator's
/// behalf, not as a failure.
export function providerErrorLine(payload: Record<string, unknown>): string {
  const provider = typeof payload.provider === 'string' && payload.provider ? payload.provider : 'the provider'
  const status = typeof payload.status === 'number' ? `answered ${payload.status}` : 'refused the call'
  const message = typeof payload.message === 'string' ? payload.message.trim() : ''
  const attempt = typeof payload.attempt === 'number' && payload.attempt > 1 ? `attempt ${payload.attempt}` : ''
  return [`${provider} ${status}`, message, 'harness retrying', attempt].filter(Boolean).join(' · ')
}

/// "git fetch from origin · o/r · main 1a2b3c4d5e6f" — the workspace fetched
/// from its read-only origin through the gateway: each commit it asked for,
/// by the branch or tag the forge's listing named it.
export function gitFetchLine(payload: Record<string, unknown>): string {
  const repository = typeof payload.repository === 'string' && payload.repository ? payload.repository : 'origin'
  const fetched = Array.isArray(payload.fetched) ? payload.fetched : []
  const parts = fetched.map((entry) => {
    const item = (typeof entry === 'object' && entry !== null ? entry : {}) as Record<string, unknown>
    const sha = typeof item.sha === 'string' ? item.sha.slice(0, 12) : ''
    const refs = Array.isArray(item.refs) ? item.refs.filter((r): r is string => typeof r === 'string') : []
    const named = refs.filter((r) => r !== 'HEAD').map((r) => r.replace(/^refs\/(heads|tags)\//, ''))
    return [named.join(', '), sha].filter(Boolean).join(' ')
  })
  return ['git fetch from origin', repository, ...parts].join(' · ')
}

/// "same call 3× in a row · run just test · still running" — the repetition
/// signal. It reads as something to look at, not as a verdict: the node does
/// not pause on repetition, because repeating a command is also what a fix-
/// then-test loop looks like.
export function repetitionLine(payload: Record<string, unknown>): string {
  const count = typeof payload.count === 'number' ? payload.count : 0
  const title = typeof payload.title === 'string' && payload.title ? toolName(payload.title) : 'the same tool call'
  return `same call ${count}× in a row · ${title}`
}

/// "workspace prepared" — the session's files are in place. Where they came
/// from is internal (see `worktreeOrigin`) and folds under the line; only
/// what the operator may act on stays on it: a main checkout left dirty, and
/// a managed clone the node could not fetch, in the node's own words
/// ("stale: last fetched at …"), so the base may be behind its forge.
export function worktreeLine(payload: Record<string, unknown>): string {
  const head = str(payload.source) === 'resumed' ? 'workspace resumed' : 'workspace prepared'
  return [head, ...worktreeNotes(payload)].join(' · ')
}

/// What the operator may act on in a workspace's record, said last on its line.
export function worktreeNotes(payload: Record<string, unknown>): string[] {
  const synced = payload.synced && typeof payload.synced === 'object' ? (payload.synced as Record<string, unknown>) : {}
  return [payload.main_checkout_dirty === true ? 'main checkout is dirty and was left alone' : '', str(synced.stale)].filter(Boolean)
}

/// "imported · on feat/x · volume tracon-workspace-9f3" — where the session's
/// files came from. The node records one shape per source: a workspace in a
/// runtime volume names its volume and has no path, while a host worktree
/// names its path and the base it started from. Only the parts the node
/// recorded are said; a field it left out is left out of the line.
export function worktreeOrigin(payload: Record<string, unknown>): string {
  const source = str(payload.source)
  const path = str(payload.path)
  const branch = str(payload.branch)
  const base = str(payload.base)
  const volume = str(payload.volume)
  return [
    source ? source.replace(/_/g, ' ') : path ? 'host worktree' : '',
    path,
    branch ? `on ${branch}` : '',
    base ? `from ${base}` : '',
    volume ? `volume ${volume}` : '',
  ]
    .filter(Boolean)
    .join(' · ')
}

/// Where the harness is running, appended to the start line. Said only when
/// there is something to say: the repository's image, or why a repository
/// that has one is not being used. A session in the plain harness image, with
/// no repository image to miss, adds nothing; nor does one on the stock base
/// that had none either.
export function sessionImage(payload: Record<string, unknown>): string {
  const note = typeof payload.image_note === 'string' && payload.image_note ? payload.image_note : ''
  switch (payload.image_source) {
    case 'stock base':
      return note ? ` · on the stock base: ${note}` : ''
    case 'prepared snapshot':
      return " · from the repository's prepared snapshot"
    // A runtime that runs its own image whatever the node names (Sprites'
    // own, `[runtime.sprites] image = "sprites"`).
    case "runtime's own image":
      return " · in the runtime's own image"
    // An older node's session on a runtime no build runs any more, in the
    // image given for it.
    case 'operator image':
      return " · in the operator's image"
  }
  if (typeof payload.image === 'string' && payload.image) return " · in the repository's image"
  return note ? ` · in the harness image: ${note}` : ''
}

/// The most recent repetition signal of the current turn, if the harness has
/// not moved on from it. Anything else since — a turn ending, a pause, a
/// resume — means the run is over and the hint has nothing left to say.
export function repetitionHint(events: Event[]): string | null {
  for (let i = events.length - 1; i >= 0; i--) {
    const kind = events[i].kind
    if (kind === 'repetition') return repetitionLine(events[i].payload)
    if (kind === 'turn_end' || kind === 'session_paused' || kind === 'session_resumed') return null
  }
  return null
}

/// A policy record worth a line of its own: "refused by policy · Bash: rm -rf
/// / · reason", or "ran without asking · the policy would have asked · …" for
/// a call the harness let through on its own rules that the node would not
/// have. A plain allow never gets here; `groupLog` folds it into its call.
export function policyLine(e: Event): string {
  const p = e.payload
  const text = (v: unknown) => (typeof v === 'string' && v.trim() ? v.trim() : '')
  const what = text(p.title) || text(p.command) || text(p.action) || 'a call'
  const why = text(p.reason)
  if (e.kind === 'policy_denied') return ['refused by policy', what, why].filter(Boolean).join(' · ')
  const would = p.policy === 'deny' ? 'refused it' : 'asked'
  const rule = text(p.rule)
  return ['ran without asking', `the policy would have ${would}${rule ? ` (${rule})` : ''}`, what]
    .filter(Boolean)
    .join(' · ')
}

/// A run with a call still waiting for its result: it reads the clock, and
/// its running calls show under the fold.
export function groupRunning(tools: ToolEntry[]): boolean {
  return tools.some((t) => !t.result)
}

/** One piece of context the node's cap kept out of a session's orientation. */
export interface MissingContext {
  what: string
  partial: boolean
  chars: number
  fetch?: string
}

export function missingContext(payload: Record<string, unknown>): MissingContext[] {
  const raw = payload.missing
  if (!Array.isArray(raw)) return []
  return raw.filter(
    (m): m is MissingContext =>
      !!m && typeof m === 'object' && typeof (m as MissingContext).what === 'string',
  )
}

/// "orientation · 22,812 chars · 4 not included" — the count is the operator's
/// cue to open the fold, where each omission is named. A bare "trimmed" told
/// them something was cut but never what, which is not something anyone can
/// act on.
export function orientationLine(payload: Record<string, unknown>): string {
  const chars = typeof payload.chars === 'number' ? payload.chars : 0
  const missing = missingContext(payload)
  // An event recorded before the node named its omissions has the old flag and
  // nothing else. Keep showing it: a vague signal still beats none, and it
  // marks the event as one whose detail is genuinely unavailable rather than
  // one where nothing was cut.
  const cut = missing.length
    ? ` · ${missing.length} ${missing.length === 1 ? 'piece' : 'pieces'} not included in full`
    : payload.trimmed
      ? ' · trimmed'
      : ''
  return `orientation · ${formatTokens(chars)} chars${cut}`
}

/// "guide \"Workspace\" (`guide-workspace`) cut short, 8,000 chars — call
/// `doc_read` for `guide-workspace`".
export function missingLine(m: MissingContext): string {
  const scope = m.partial ? 'cut short' : 'not included'
  const size = m.chars > 0 ? `, ${formatTokens(m.chars)} chars` : ''
  return `${m.what} ${scope}${size}${m.fetch ? ` — ${m.fetch}` : ''}`
}

/** One line of the log for an event with no markup of its own. */
export interface EventLine {
  text: string
  /** `sys` is the node talking to itself; the rest are `mark` lines in that colour. */
  tone: 'sys' | 'mark' | 'wait' | 'crit' | 'ok'
  /** A link after the text: a forge URL, or a route in this app. */
  href?: string
  link?: string
  /** The raw id of the record `link` names: on hover and to copy. */
  id?: string
}

function str(v: unknown): string {
  return typeof v === 'string' ? v.trim() : ''
}

function num(v: unknown): number | null {
  return typeof v === 'number' && Number.isFinite(v) ? v : null
}

function line(tone: EventLine['tone'], parts: unknown[], href?: string, link?: string, id?: string): EventLine {
  const text = parts.filter((p) => typeof p === 'string' && p).join(' · ')
  return href ? { text, tone, href, link, ...(id ? { id } : {}) } : { text, tone }
}

/// A pause or resume reason, unless it is the node's stand-in for none.
function ownReason(v: unknown): string {
  const reason = str(v)
  return /^operator (paused|resumed) the session$/.test(reason) ? '' : reason
}

/// A forge URL without its scheme and host: "cosmic-example/orbit/pull/418".
function forgePath(url: string): string {
  try {
    const u = new URL(url)
    return u.pathname.replace(/^\/+|\/+$/g, '') || u.host
  } catch {
    return url
  }
}

/// The line for every event kind Log.svelte gives no markup of its own, or
/// null for a kind this does not know. Only what the node recorded: a field
/// it left out is left out of the line, never filled with a guess.
/** What a `context_saved` says: what was saved, before what, and how much
 *  of it there is; or that the save failed, which leaves nothing to read. */
export function savedLine(p: Record<string, unknown>): [EventLine['tone'], string[]] {
  const before =
    str(p.before) === 'restart' ? 'before the harness restarted' : str(p.before) === 'suspend' ? 'as it was suspended' : 'before compacting'
  if (str(p.error)) return ['crit', [`could not save the conversation ${before}`, str(p.error)]]
  const transcripts = num(p.transcript_files) ?? 0
  const pad = num(p.scratchpad_files) ?? 0
  const what = [
    transcripts > 0 ? `the harness's transcript` : '',
    pad > 0 ? `${pad} scratchpad ${pad === 1 ? 'file' : 'files'}` : 'an empty scratchpad',
  ].filter(Boolean)
  return ['sys', [`full conversation saved ${before}`, `with ${what.join(' and ')}`]]
}

/** Who sent a `session_message`, as the recipient reads it: a session by
 *  name, or a harness the operator runs by its lane. */
export function senderName(from: Record<string, unknown>): string {
  const name = str(from.name)
  if (str(from.session_id)) return `session ${name || str(from.session_id)}`
  return name ? `${name}, your own harness` : 'your own harness'
}

export function eventLine(e: Event): EventLine | null {
  const p = e.payload
  switch (e.kind) {
    case 'attachments_staged': {
      const files = stagedOf(p)
      const what = files.length === 1 ? 'attached 1 file' : `attached ${files.length} files`
      return line('sys', [what, ...files.map((f) => `${f.path || f.name} (${f.type}, ${sizeText(f.size)})`)])
    }
    case 'session_message': {
      // One agent writing to another session: on the sender, where it went;
      // on the recipient, Log.svelte's own row, which says whose it is.
      const to = (p.to ?? {}) as Record<string, unknown>
      const from = (p.from ?? {}) as Record<string, unknown>
      if (str(p.direction) === 'in') return line('mark', [`message from an agent · ${senderName(from)}`, `“${str(p.text)}”`, 'not from you, and it grants nothing'])
      return line('sys', [`message to ${str(to.name) || 'a session'}`, `“${str(p.text)}”`])
    }
    case 'session_started_by_agent':
      return line('sys', ['started by an agent', str(p.by)])
    case 'prompt_delivered': {
      const n = Array.isArray(p.message_ids) ? p.message_ids.length : 1
      const what = n === 1 ? 'your queued message reached the agent' : `your ${n} queued messages reached the agent`
      return line('mark', [what, `in the ${str(p.tool) || 'tool'} result`])
    }
    case 'session_paused': {
      const source = str(p.source)
      // The exhaustion line just before says what the provider did and what
      // happens next; repeating its sentence here says it twice.
      if (source === 'exhausted') return line('wait', ['paused', 'its provider is exhausted'])
      // The node's reason carries the numbers and the way on.
      if (source === 'budget') return line('wait', ['paused', str(p.reason) || 'it spent its token budget'])
      // Its provider refused a sign-in that can no longer be renewed.
      if (source === 'sign_in') return line('wait', [str(p.reason) || 'waiting for a sign-in'])
      const who = source === 'watchdog' ? 'paused by the node' : 'paused by the operator'
      return line('wait', [who, ownReason(p.reason)])
    }
    case 'session_resumed': {
      const who = str(p.source) === 'wake' ? 'resumed by the node' : 'resumed by the operator'
      return line('mark', [who, ownReason(p.reason)])
    }
    case 'harness_restarted': {
      const code = num(p.exit_code)
      const exited = code === null ? 'the harness stopped' : `the harness stopped (exit ${code})`
      switch (str(p.outcome)) {
        case 'restored':
          return line('wait', [
            exited,
            p.interrupted_turn === true ? 'restarted on this session; the cut turn carries on' : 'restarted on this session',
          ])
        case 'refused':
          return line('crit', [exited, str(p.reason) || 'not restarted again'])
        default:
          return line('crit', [exited, `could not restart: ${str(p.reason) || 'no reason given'}`])
      }
    }
    case 'context_compacting': {
      const trigger = str(p.trigger)
      const why =
        trigger === 'manual'
          ? 'on request'
          : trigger === 'overflow'
            ? 'the model refused it as too long'
            : trigger === 'threshold'
              ? 'it is near the context window'
              : ''
      return line('wait', ['compacting the conversation…', why])
    }
    case 'context_compacted': {
      // The harness's own estimates, so said as roughly.
      const before = num(p.tokens_before)
      const after = num(p.tokens_after)
      const size = before !== null && after !== null ? `~${formatTokens(before)} → ~${formatTokens(after)} tokens` : ''
      const summarised = num(p.summarised_messages) ?? 0
      const pruned = num(p.pruned_results) ?? 0
      const what = [
        summarised > 0 ? `${summarised} earlier messages summarised` : '',
        pruned > 0 ? `${pruned} old tool ${pruned === 1 ? 'output' : 'outputs'} cut` : '',
      ].filter(Boolean)
      const trigger = str(p.trigger)
      const why =
        trigger === 'overflow'
          ? 'context compacted after the model refused it as too long'
          : trigger === 'manual'
            ? 'context compacted on request'
            : 'context compacted'
      return line('sys', [why, size, what.join(', ')])
    }
    case 'context_saved':
      return line(...savedLine(p))
    case 'budget_changed': {
      const from = num(p.from) ?? 0
      const to = num(p.to) ?? 0
      const verb = from === 0 ? 'set' : to === 0 ? 'removed' : to > from ? 'raised' : 'lowered'
      const side = (n: number) => (n === 0 ? 'no budget' : formatTokens(n))
      return line('sys', [`budget ${verb}`, `${side(from)} → ${side(to)}${to === 0 ? '' : ' tokens'}`])
    }
    case 'placement': {
      // Where the session runs, when the node had to decide it. A runtime no
      // build runs any more, the card that asked about it and checks placed
      // apart are an older node's, read back from its sessions.
      const retired = (v: unknown) => retiredRuntime(str(v))
      const where = (v: unknown) => retired(v)?.name ?? (str(v) ? `this node (${str(v)})` : '')
      if (str(p.for) === 'checks') {
        const gone = retired(p.provider)
        if (str(p.decision) === 'place' && gone) return line('mark', [`checks ran on ${gone.name}`, str(p.short)])
        return line('sys', ['checks run on this node', str(p.short) ? `in its line: ${str(p.short)}` : ''])
      }
      switch (str(p.decision)) {
        case 'place':
          return line(retired(p.provider) ? 'mark' : 'sys', [`runs on ${where(p.provider)}`])
        case 'ask':
          return line('wait', [`asked whether to run on ${where(p.offer) || 'another provider'}`, str(p.reason)])
        case 'refuse':
          return line('crit', ['no sandbox provider can take it', str(p.reason)])
        default:
          return line('sys', ['placement decided'])
      }
    }
    case 'workspace_prepared': {
      // The repository's own `prepare`, run on the workspace before the
      // harness started; what it cost the start is said either way.
      const took = num(p.ms) !== null ? formatDuration(num(p.ms)!) : ''
      const commands = Array.isArray(p.commands) ? p.commands.filter((c): c is string => typeof c === 'string') : []
      switch (str(p.outcome)) {
        case 'prepared':
          return line('mark', ['workspace prepared', commands.join(' · '), took])
        case 'from_snapshot': {
          const commit = str(p.commit)
          return line('mark', ['workspace prepared', commit ? `from the snapshot of ${commit.slice(0, 8)}` : 'from the snapshot', took])
        }
        case 'failed': {
          // Why it failed, without the node's own "the session starts
          // without it", which the line says already.
          const detail = str(p.detail).replace(/[;,.]?\s*the session starts without it\.?$/, '').replace(/\.$/, '')
          return line('crit', ['workspace not prepared', detail || 'preparation failed', 'the session started without it', took])
        }
        case 'timed_out': {
          const limit = num(p.timeout_secs)
          return line('crit', ['workspace not prepared', limit !== null ? `timed out after ${formatDuration(limit * 1000)}` : 'timed out', 'the session started without it'])
        }
        case 'cancelled':
          return line('mark', ['workspace preparation stopped', str(p.reason)])
        default:
          return line('sys', ['workspace not prepared', str(p.reason)])
      }
    }
    case 'workspace_sync': {
      // Taking the sandbox's work back to the node. Recorded for the first
      // failure in a run, the success that ends one, and the sandbox's last
      // take-back: a failure means the node's copy is older than the work.
      const why = str(p.why)
      const exit = why === 'exit'
      const took = num(p.ms) !== null ? formatDuration(num(p.ms)!) : ''
      const failures = num(p.failures) ?? 0
      const files = num(p.files)
      const what = files !== null && files > 0 ? `${files} files, ${formatBytes(num(p.bytes) ?? 0)}` : ''
      switch (str(p.outcome)) {
        case 'ok': {
          const recovered = num(p.recovered) ?? 0
          if (recovered > 0)
            return line('ok', [
              'work taken back again',
              `after ${recovered} failed ${recovered === 1 ? 'sync' : 'syncs'}`,
              why,
              what,
              took,
            ])
          return line('mark', [exit ? 'work taken back as the sandbox ended' : 'work taken back', what, took])
        }
        case 'failed':
        case 'timed_out':
          return line('crit', [
            exit ? 'the sandbox ended with changes the node may not have' : 'work not taken back',
            exit ? '' : why,
            str(p.error) || (str(p.outcome) === 'timed_out' ? 'timed out' : ''),
            failures > 1 ? `${failures} failures in a row` : '',
            exit ? '' : 'the node keeps its last copy',
          ])
        default:
          return line('sys', ['work taken back', why])
      }
    }
    case 'check_prepared': {
      // The candidate's `prepare`, run once before a submission's checks. A
      // failure is reported here, once: the checks it kept from running get
      // no result of their own.
      const took = num(p.ms) !== null ? formatDuration(num(p.ms)!) : ''
      if (p.ok === true) return line('mark', ['dependencies prepared', 'once for this run', took])
      const notRun = Array.isArray(p.not_run) ? p.not_run.filter((c): c is string => typeof c === 'string') : []
      return line('crit', [
        str(p.reason) || 'preparation failed',
        notRun.length ? `no check was run: ${notRun.join(', ')}` : 'no check was run',
        took,
      ])
    }
    case 'published': {
      const url = str(p.url)
      return line('ok', ['published', url ? forgePath(url) : ''], url || undefined, url ? 'open' : undefined)
    }
    case 'change_ready': {
      // The change the review publishes to marked ready, or turned back into
      // a draft while another revision is coming, by whom and why.
      const number = num(p.number)
      const change = number !== null ? `change #${number}` : 'change'
      const by = str(p.by)
      const byWho = by ? `by the ${by}` : ''
      if (p.ready === true) return line('ok', [`${change} marked ready`, byWho])
      return line('wait', [`${change} turned back into a draft`, byWho, str(p.reason)])
    }
    case 'conversation_resumed': {
      // The operator asked a session that had ended or was put away: the same
      // session, its harness started again in its own conversation.
      const suspended = str(p.from_state) === 'suspended'
      if (str(p.outcome) === 'resumed' && p.by_node === true) {
        return line('mark', [suspended ? 'carried on after it was suspended' : 'carried on after it ended', 'in its own conversation'])
      }
      if (str(p.outcome) === 'resumed') {
        return line('mark', [
          suspended ? 'asked again after it was suspended' : 'asked again after it ended',
          p.compact === true ? 'compacting its conversation first' : 'in its own conversation',
        ])
      }
      return line(p.gone === true ? 'crit' : 'wait', [
        p.gone === true ? 'its conversation cannot be restored' : 'could not be asked again',
        str(p.reason),
        suspended ? 'left suspended' : 'left as it ended',
      ])
    }
    case 'carried_on': {
      // The node carried the work on: in its own conversation, or in a new
      // session with the handoff, and why it could not be reopened.
      if (str(p.how) === 'in_place') return line('mark', ['carried on in its own conversation'])
      return line('wait', ['carried on in a new session', str(p.reason)])
    }
    case 'subagent_message': {
      // "the session → look · and the hidden ones?"
      const who = (name: unknown, fallback: string) => (name === 'operator' ? 'you' : str(name) || fallback)
      return line('mark', [`${who(p.from, 'the session')} → ${who(p.to, 'the session')}`, str(p.text)])
    }
    case 'subagent_stopped':
      return line('wait', ['you stopped a sub-agent', str(p.id).split('/').at(-1)])
    case 'ci_follow_up': {
      // "CI failed on `node`, reopened, follow-up 1 of 2"
      const checks = Array.isArray(p.checks) ? p.checks.map((c) => `\`${String(c)}\``).join(', ') : ''
      const outcome = str(p.outcome)
      const count = `follow-up ${num(p.count) ?? 0} of ${num(p.max) ?? 0}`
      if (outcome === 'capped') return line('wait', [`CI failed on ${checks}`, str(p.reason) || 'the cap is reached'])
      if (outcome === 'refused') return line('crit', [`CI failed on ${checks}`, count, str(p.reason) || 'it could not be brought back'])
      const how = outcome === 'prompted' ? 'told' : outcome === 'continued' ? 'carried on in a new session' : outcome
      return line('mark', [`CI failed on ${checks}`, how, count])
    }
    case 'session_suspended': {
      const idle = num(p.idle_ms)
      // Put away while it waited on the operator: a node stopping, or nobody
      // having started it by hand.
      if (Array.isArray(p.waiting_on)) return line('mark', ['suspended', str(p.reason) || 'waiting on you'])
      return line('mark', ['suspended', idle !== null ? `idle ${formatDuration(idle)} after publishing` : 'idle after publishing'])
    }
    case 'sandbox_paused': {
      // Put away rather than released: everything in it kept, brought back
      // as it was when the session is needed.
      const idle = num(p.idle_ms)
      const why = Array.isArray(p.waiting_on) ? 'waiting on you' : idle !== null ? `idle ${formatDuration(idle)} after publishing` : str(p.reason)
      return line('mark', ['sandbox paused', why, 'everything in it kept'])
    }
    case 'sandbox_brought_back': {
      const away = num(p.paused_ms)
      return line('mark', [
        'sandbox brought back',
        str(p.why) ? `for ${str(p.why)}` : '',
        away !== null ? `after ${formatDuration(away)}` : '',
        p.restarted === true ? 'its harness started again after the node restarted' : '',
      ])
    }
    case 'sandbox_released': {
      // Today's behaviour, as the fallback: the session carries on in a new sandbox.
      const tone = p.reason === 'pause_failed' || p.reason === 'bring_back_failed' ? 'wait' : 'mark'
      return line(tone, ['sandbox released', str(p.why) || str(p.reason)])
    }
    case 'approval_settled': {
      const state = str(p.state) || 'settled'
      if (state === 'withdrawn') {
        // Taken back by the plugin that raised it: nobody decided it.
        const by = str(p.withdrawn_by).replace(/^plugin:/, '')
        return line('mark', ['card withdrawn', by ? `by plugin ${by}` : 'by its plugin', str(p.reason)])
      }
      const tone = state === 'succeeded' ? 'ok' : state === 'failed' ? 'crit' : state === 'uncertain' ? 'wait' : 'mark'
      const what = state === 'uncertain' ? 'outcome unknown' : state
      return line(tone, [`approved call ${what}`, str(p.tool), state === 'succeeded' ? '' : str(p.reason)])
    }
    case 'candidate_verified': {
      const sha = str(p.head_sha).slice(0, 12)
      return line('ok', ['checks passed', sha ? `at ${sha}` : '', p.reused === true ? 'evidence reused' : ''])
    }
    case 'review_decision': {
      const decision = str(p.decision)
      const said: Record<string, [string, EventLine['tone']]> = {
        approved: ['review approved', 'ok'],
        rejected: ['review rejected', 'crit'],
        revise: ['review sent back with notes', 'wait'],
      }
      const [text, tone] = said[decision] ?? [`review ${decision || 'decided'}`, 'mark']
      const waited = num(p.waiting_ms)
      // A publication the operator finished by hand and the node verified.
      const reconciled = str(p.reconciled)
      if (reconciled) return line('ok', ['review recorded as published', `at ${reconciled}`, 'by the operator'])
      return line(tone, [text, 'by the operator', waited !== null ? `after ${formatDuration(waited)} waiting` : ''])
    }
    case 'moved': {
      // The work moved to a session on another node, which confirmed its
      // import; this session ends right after.
      const to = str(p.to_session)
      const name = to ? nameOf('session', to) : ''
      return line('mark', ['moved to another node', to ? `continues as ${name}` : ''], to ? `/sessions/${to}` : undefined, name || undefined, to || undefined)
    }
    case 'forked': {
      // A fork of this session started, on this node or another; this
      // session carries on as it was.
      const to = str(p.to_session)
      const name = to ? nameOf('session', to) : ''
      const branch = str(p.branch)
      return line('mark', ['forked', to ? `as ${name}` : '', branch ? `on ${branch}` : ''], to ? `/sessions/${to}` : undefined, name || undefined, to || undefined)
    }
    case 'review_taken_over': {
      // The continuation took over a review the attempt before it left open
      // or sent back for changes; the link is that attempt.
      const from = str(p.from_session)
      const what = str(p.state) === 'revising' ? 'review sent back for changes taken over' : 'open review taken over'
      const name = from ? nameOf('session', from) : ''
      return line('mark', [what, from ? `from ${name}` : ''], from ? `/sessions/${from}` : undefined, name || undefined, from || undefined)
    }
    case 'provider_exhausted': {
      const note = exhaustionNote(p as unknown as SessionExhaustion)
      const provider = str(p.provider) || 'its provider'
      return line('wait', [note?.title ?? `${provider} is exhausted`, str(p.reason), note?.detail ?? str(p.note)])
    }
    case 'exhaustion_boundary': {
      const carried = str(p.outcome) === 'falling_back'
      return line('sys', ['the cut-off turn has settled', carried ? 'the fallback carries on from here' : 'the work resumes from here'])
    }
    case 'exhaustion_wake': {
      const outcome = str(p.outcome)
      const note = str(p.note)
      switch (outcome) {
        case 'resumed':
          return line('mark', ["the provider's limit reset", 'resumed', note])
        case 'continued': {
          const next = str(p.continued_by)
          return line('mark', ['continued in a new session', str(p.model) ? `on ${str(p.model)}` : '', note], next ? `/sessions/${next}` : undefined, next ? nameOf('session', next) : undefined, next || undefined)
        }
        case 'held':
          return line('wait', ['held for you', note])
        case 'operator':
          return line('mark', ['taken over by the operator', note])
        case 'abandoned':
          return line('sys', ['not woken', note])
        default:
          return line('mark', ['exhaustion', outcome, note])
      }
    }
    case 'sign_in_wait': {
      const provider = str(p.provider)
      switch (str(p.outcome)) {
        case 'waiting':
          return line('wait', [`waiting for a sign-in to ${provider || 'its provider'}`, 'it carries on once a new one is here'])
        case 'resumed':
          return line('mark', [`a new sign-in to ${provider || 'its provider'} arrived`, 'resumed'])
        case 'ended':
          return line('sys', ['no new sign-in arrived', str(p.note)])
        default:
          return line('mark', ['sign-in wait', str(p.outcome)])
      }
    }
    case 'uncertain': {
      const cleared = str(p.cleared)
      if (cleared) return line('sys', ['outcome settled', cleared])
      return line('wait', ['outcome unknown', str(p.reason), 'new prompts refused until it settles'])
    }
    case 'child_session':
      return line('wait', ['the harness started its own session', str(p.child)])
    case 'pty_opened': {
      if (str(p.phase) === 'attach') return line('wait', ['terminal attached', str(p.pty_id)])
      const args = Array.isArray(p.args) ? p.args.filter((a) => typeof a === 'string') : []
      const command = [str(p.command), ...args].filter(Boolean).join(' ')
      return line('wait', ['terminal opened', command, str(p.cwd) ? `in ${str(p.cwd)}` : '', 'what is typed in it is not recorded'])
    }
    case 'pty_closed': {
      const duration = num(p.duration_ms)
      const what = str(p.phase) === 'detached' ? 'terminal detached' : 'terminal closed'
      return line('sys', [what, duration !== null ? `after ${formatDuration(duration)}` : '', str(p.reason)])
    }
    case 'service': {
      const state = str(p.state) || 'changed'
      const tone = state === 'failed' ? 'crit' : state === 'ready' ? 'ok' : 'mark'
      return line(tone, [`service ${str(p.name) || 'unnamed'} ${state}`, str(p.detail)])
    }
    case 'provider_cli_ran': {
      // What a provider CLI the node ran for the agent did: its arguments
      // and how it ended.
      const words = (v: unknown) => (Array.isArray(v) ? v.filter((a) => typeof a === 'string').join(' ') : '')
      const argv = words(p.argv)
      // The entry's fixed arguments, as configured, apart from the agent's.
      const fixed = words(p.fixed)
      const head = `ran ${str(p.cli) || 'a provider CLI'}${fixed ? ` [fixed: ${fixed}]` : ''}${argv ? ` ${argv}` : ''}`
      const how = p.approval_id ? 'allowed by the operator' : ''
      if (str(p.error)) return line('crit', [head, str(p.error)])
      if (p.timed_out === true) return line('crit', [head, 'stopped at its timeout', how])
      const code = num(p.exit)
      // The digests stay in the record; the line says how much was printed.
      const stdout = num(((p.stdout ?? {}) as Record<string, unknown>).bytes)
      return line(code === 0 ? 'mark' : 'crit', [
        head,
        code === null ? 'killed' : `exit ${code}`,
        how,
        stdout !== null ? `${stdout} bytes of output` : '',
      ])
    }
    case 'abandoned':
      return line('mark', ['abandoned', str(p.summary) || str(p.reason)])
    case 'web_fetched': {
      // What the agent read through the node, as evidence: where, what came
      // back, and the body's digest.
      const url = str(p.url)
      if (str(p.error)) return line('crit', ['fetch failed', url, str(p.error)])
      const moved = str(p.final_url) && str(p.final_url) !== url ? `→ ${str(p.final_url)}` : ''
      const digest = str(p.sha256) ? `sha256 ${shortHash(str(p.sha256))}` : ''
      const by = str(p.decided_by) === 'operator' ? 'the operator allowed it' : str(p.decided_by) === 'grant' ? "on the channel's fetch list" : ''
      return line('sys', [`fetched ${url}`, moved, typeof p.status === 'number' ? String(p.status) : '', digest, by])
    }
    case 'web_searched': {
      // A search sent to the node's one provider: what was asked, how many
      // results came back, and what it counted toward the day's spend.
      const query = `“${str(p.query)}”`
      const provider = str(p.provider) === 'kagi' ? 'Kagi' : str(p.provider) === 'duckduckgo' ? 'DuckDuckGo' : str(p.provider)
      if (str(p.status) !== 'ok') return line('crit', [`search failed`, query, str(p.error) || str(p.status)])
      const n = typeof p.results === 'number' ? p.results : 0
      const usd = typeof p.usd === 'number' && p.usd > 0 ? `$${p.usd.toFixed(3)}` : ''
      return line('sys', [`searched ${provider} for ${query}`, `${n} ${n === 1 ? 'result' : 'results'}`, usd])
    }
    default:
      return null
  }
}

/// A kind nobody taught the log: its name in words and its short fields,
/// "some kind · name postgres · state ready", never a bare identifier. A
/// stand-in until it gets a line of its own; the test over the node's kinds
/// is what notices one is missing.
export function fallbackLine(e: Event): EventLine {
  const fields = Object.entries(e.payload)
    .filter(([, v]) => (typeof v === 'string' && v.trim() && v.length <= 80) || typeof v === 'number' || typeof v === 'boolean')
    .slice(0, 3)
    .map(([k, v]) => `${k.replace(/_/g, ' ')} ${String(v).trim()}`)
  return line('sys', [e.kind.replace(/_/g, ' '), ...fields])
}
