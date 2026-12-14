// The session transcript as rows on a clock: what `groupLog` grouped, put in
// turns with a header each, the boot records gathered at the top, an ask and
// its answer joined into one card, and a dashed row where nothing happened
// for a while. Log.svelte draws what this returns; everything here is pure,
// so it is tested here.

import { formatTokens } from './format'
import { CALL_ICON, ICON, type CallIcon } from './icons'
import type { LogEntry, ToolEntry } from './log'
import { mcpTool } from './nodetools'
import { callKind, callState, formatSpan } from './transcript'
import type { Event } from './types'

function str(v: unknown): string {
  return typeof v === 'string' ? v.trim() : ''
}

function num(v: unknown): number | null {
  return typeof v === 'number' && Number.isFinite(v) ? v : null
}

/// Time since the session started, for the gutter: "0:07", "12:40", then
/// "1:02:19" past the hour. Never negative: an event stamped before the
/// start reads as 0:00.
export function formatElapsed(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000))
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  const sec = String(s % 60).padStart(2, '0')
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${sec}` : `${m}:${sec}`
}

/// When the session's clock starts: its `session_started`, else the first
/// event it has.
export function sessionStart(events: Event[]): number {
  return events.find((e) => e.kind === 'session_started')?.at_ms ?? events[0]?.at_ms ?? 0
}

/// A call's icon: the kind the policy or harness gave it, and from its tool's
/// name what that does not say (a new file, a subagent, a plugin's tool).
export function callIcon(t: ToolEntry): CallIcon {
  const title = str(t.call.payload.title)
  const name = title.split(/[\s:(]/)[0].toLowerCase()
  if (t.children?.length || name === 'task' || name === 'agent') return 'subagent'
  if (name === 'write') return 'write'
  const kind = callKind(t)
  if (kind === 'node') return 'node'
  if (kind === 'think') return 'plan'
  if (['read', 'edit', 'execute', 'search', 'fetch'].includes(kind)) return kind as CallIcon
  if (mcpTool(title)) return 'mcp'
  return 'other'
}

export interface Segment {
  text: string
  /** `head` is a command's first word, `op` an operator between commands. */
  tone: 'head' | 'rest' | 'op'
}

/// A shell command split for drawing: the first word of each command
/// between `&&`, `||`, `;` and `|` is its head, the operators are dim, and
/// what is in quotes never splits.
export function commandSegments(command: string): Segment[] {
  const out: Segment[] = []
  let buf = ''
  let quote = ''
  let start = true
  const flush = () => {
    if (!buf) return
    if (start) {
      const m = /^(\s*)(\S+)([\s\S]*)$/.exec(buf)
      if (m) {
        if (m[1]) out.push({ text: m[1], tone: 'rest' })
        out.push({ text: m[2], tone: 'head' })
        if (m[3]) out.push({ text: m[3], tone: 'rest' })
        start = false
      } else out.push({ text: buf, tone: 'rest' })
    } else out.push({ text: buf, tone: 'rest' })
    buf = ''
  }
  for (let i = 0; i < command.length; i++) {
    const c = command[i]
    if (quote) {
      buf += c
      if (c === '\\' && quote === '"' && i + 1 < command.length) buf += command[++i]
      else if (c === quote) quote = ''
      continue
    }
    if (c === '"' || c === "'") {
      quote = c
      buf += c
      continue
    }
    const two = command.slice(i, i + 2)
    const op = two === '&&' || two === '||' ? two : c === ';' || c === '|' ? c : ''
    if (op) {
      flush()
      out.push({ text: op, tone: 'op' })
      i += op.length - 1
      start = true
      continue
    }
    buf += c
  }
  flush()
  return out
}

export interface RunChip {
  icon: CallIcon
  glyph: string
  count: number
}

/// A folded run's chips: one per kind of call, in the order each kind first
/// appears, with how many of it the run made, and how many calls failed.
export function runChips(tools: ToolEntry[]): { chips: RunChip[]; failed: number } {
  const counts = new Map<CallIcon, number>()
  for (const t of tools) {
    const icon = callIcon(t)
    counts.set(icon, (counts.get(icon) ?? 0) + 1)
  }
  return {
    chips: [...counts].map(([icon, count]) => ({ icon, glyph: CALL_ICON[icon], count })),
    failed: tools.filter((t) => callState(t) === 'failed').length,
  }
}

/// The lines a `Write` call writes, for the `+N` beside it; null when its
/// input does not carry the content.
export function writtenLines(t: ToolEntry): number | null {
  const input = t.call.payload.raw_input
  if (!input || typeof input !== 'object') return null
  const content = (input as Record<string, unknown>).content
  if (typeof content !== 'string') return null
  if (!content) return 0
  return content.split('\n').length - (content.endsWith('\n') ? 1 : 0)
}

/// The calls a folded run keeps in view under its summary: what failed,
/// what has been running a while (`running`, already filtered by the
/// caller's clock), and each new file written.
export function underFold(tools: ToolEntry[], running: Set<ToolEntry>): ToolEntry[] {
  return tools.filter((t) => callState(t) === 'failed' || running.has(t) || callIcon(t) === 'write')
}

export interface TurnSummary {
  ms: number | null
  output: number | null
  total: number | null
  /** cached_read_tokens / total_tokens, 0..1; null when not counted. */
  cached: number | null
  /** What the turn cost, from consecutive `usage.cost_usd`; null when unknown. */
  cost: number | null
  /** What else the end said: the harness's request limit, a compaction. */
  note: string
}

/// A turn's header chips, out of its `turn_end`, when it started, and the
/// cost the session had reached before it and by its end.
export function turnSummary(end: Event, startMs: number | null, costBefore: number | null, costAfter: number | null): TurnSummary {
  const p = end.payload
  const usage = (p.usage && typeof p.usage === 'object' ? p.usage : {}) as Record<string, unknown>
  const total = num(usage.total_tokens) ?? num(p.charged_tokens)
  const cachedRead = num(usage.cached_read_tokens)
  const stop = str(p.stop_reason)
  const note =
    stop === 'max_turn_requests'
      ? "stopped at the harness's request limit · a prompt carries on"
      : stop === 'nothing_to_compact'
        ? 'nothing to compact'
        : p.compact === true
          ? 'compacted'
          : stop === 'interrupted'
            ? 'interrupted'
            : ''
  return {
    ms: startMs !== null && end.at_ms >= startMs ? end.at_ms - startMs : null,
    output: num(usage.output_tokens),
    total,
    cached: total && cachedRead !== null ? cachedRead / total : null,
    cost: costAfter !== null && costBefore !== null && costAfter >= costBefore ? costAfter - costBefore : null,
    note,
  }
}

/// The header's chips as text: "51m 29s", "94.8k out", "23.2M in · 94%
/// cached", "$12.60", then the note.
export function turnChips(s: TurnSummary): string[] {
  const cache = s.cached === null ? '' : s.cached > 0 ? ` · ${Math.round(s.cached * 100)}% cached` : ' · cold cache'
  return [
    s.ms !== null ? formatSpan(s.ms) : '',
    s.output !== null ? `${formatTokens(s.output)} out` : '',
    s.total !== null ? `${formatTokens(s.total)} in${cache}` : '',
    s.cost !== null ? `$${s.cost.toFixed(2)}` : '',
    s.note,
  ].filter(Boolean)
}

export type AskState = 'pending' | 'allowed' | 'denied'

/** An ask and what became of it, joined from up to four records. */
export interface Ask {
  key: string
  /** The approval card's id, for its link, when there is a card. */
  approval: string
  refused?: Event
  request?: Event
  answer?: Event
  expired?: Event
  /** When it was first asked: the earliest of its records. */
  at_ms: number
  state: AskState
}

function askKey(e: Event): string {
  return str(e.payload.approval_id) || str(e.payload.permission_id) || e.ref_id || ''
}

/// Every ask in the log by its key: an egress refusal, the permission
/// request it raised and the later answer or expiry, joined by
/// `approval_id` / `permission_id`.
export function joinAsks(events: Event[]): Map<string, Ask> {
  const asks = new Map<string, Ask>()
  for (const e of events) {
    if (!['egress_refused', 'permission_request', 'permission_answer', 'permission_expired'].includes(e.kind)) continue
    const key = askKey(e) || (e.kind === 'egress_refused' ? `egress:${e.seq}` : '')
    if (!key) continue
    const ask = asks.get(key) ?? { key, approval: str(e.payload.approval_id), at_ms: e.at_ms, state: 'pending' as AskState }
    if (e.kind === 'egress_refused') ask.refused ??= e
    if (e.kind === 'permission_request') ask.request ??= e
    if (e.kind === 'permission_answer') ask.answer = e
    if (e.kind === 'permission_expired') ask.expired = e
    ask.approval ||= str(e.payload.approval_id)
    ask.at_ms = Math.min(ask.at_ms, e.at_ms)
    asks.set(key, ask)
  }
  for (const ask of asks.values()) ask.state = askState(ask)
  return asks
}

function askState(ask: Ask): AskState {
  if (ask.answer) {
    const p = ask.answer.payload
    const state = str(p.state)
    const option = str(p.option_id).toLowerCase()
    if (state === 'rejected' || state === 'changes_requested' || /^(reject|deny)/.test(option)) return 'denied'
    return 'allowed'
  }
  if (ask.expired) return 'denied'
  // A refused host nobody was asked about is settled as it stands.
  if (ask.refused && !ask.request && !ask.approval) return 'denied'
  return 'pending'
}

/// The ask's record its card is drawn at: its first.
export function askAnchor(ask: Ask): Event | undefined {
  return [ask.refused, ask.request].filter((e): e is Event => !!e).sort((a, b) => a.seq - b.seq)[0]
}

/// What the ask's card says it is about: the host refused, else the
/// request's title.
export function askTitle(ask: Ask): string {
  const host = str(ask.refused?.payload.host)
  if (host) return `${host} is not reachable from a session`
  return str(ask.request?.payload.title) || 'permission asked'
}

/// What became of a settled ask: the answer, who decided it, how long it
/// waited. "allowed for this repository · by you · waited 4m 58s".
export function askOutcome(ask: Ask): string {
  const settled = ask.answer ?? ask.expired
  const waited = settled ? `waited ${formatSpan(settled.at_ms - ask.at_ms)}` : ''
  if (ask.answer) {
    const p = ask.answer.payload
    const option = (str(p.option_id) || str(p.state) || 'answered').replace(/_/g, ' ')
    const by = str(p.decided_by)
    const who = !by || by === 'operator' ? 'by you' : `by ${by.replace(/^plugin:/, 'plugin ')}`
    const grant = str(p.grant) ? `for this session: ${str(p.grant)}` : ''
    return [option, grant, who, waited].filter(Boolean).join(' · ')
  }
  if (ask.expired) return [str(ask.expired.payload.reason) || 'denied: unanswered', waited].filter(Boolean).join(' · ')
  if (ask.refused && !ask.request) return "not asked · add it to this repository's egress"
  return ''
}

/// A long quiet between two rows, for the dashed gap row.
export const GAP_MS = 2 * 60_000

export interface Gap {
  ms: number
  waiting: boolean
}

/// The session's state at `at`: the last `state` record at or before it.
export function stateAt(events: Event[], at: number): string {
  let state = ''
  for (const e of events) {
    if (e.at_ms > at) break
    if (e.kind === 'state') state = str(e.payload.state)
  }
  return state
}

/// A gap between rows stamped `from` and `to`, when it is long enough to
/// say: "waiting on you" when the session was waiting on the operator for
/// it, otherwise quiet.
export function gapBetween(events: Event[], from: number, to: number): Gap | null {
  if (!(from > 0 && to - from >= GAP_MS)) return null
  return { ms: to - from, waiting: stateAt(events, from) === 'waiting_on_you' }
}

export function gapText(g: Gap): string {
  return `${g.waiting ? 'waiting on you' : 'quiet'} · ${formatSpan(g.ms)}`
}

export type TimeBucket = 'running' | 'waiting' | 'other'

export interface TimeSpan {
  bucket: TimeBucket
  ms: number
}

function bucketOf(state: string): TimeBucket {
  return state === 'running' ? 'running' : state === 'waiting_on_you' ? 'waiting' : 'other'
}

/// Where the session's time went, from its `state` records up to `end`:
/// running, waiting on the operator, and everything else, as consecutive
/// spans with neighbours of one bucket merged. Time before the first state
/// record, and after a terminal one, is not counted.
export function timeByState(events: Event[], end: number): TimeSpan[] {
  const states = events.filter((e) => e.kind === 'state')
  const out: TimeSpan[] = []
  for (let i = 0; i < states.length; i++) {
    const state = str(states[i].payload.state)
    if (['closed', 'failed', 'killed_budget'].includes(state)) break
    const until = i + 1 < states.length ? states[i + 1].at_ms : end
    const ms = Math.max(0, until - states[i].at_ms)
    if (!ms) continue
    const bucket = bucketOf(state)
    const last = out[out.length - 1]
    if (last?.bucket === bucket) last.ms += ms
    else out.push({ bucket, ms })
  }
  return out
}

/// Each bucket's total, for the bar's legend.
export function timeTotals(spans: TimeSpan[]): Record<TimeBucket, number> {
  const totals: Record<TimeBucket, number> = { running: 0, waiting: 0, other: 0 }
  for (const s of spans) totals[s.bucket] += s.ms
  return totals
}

/** Kinds that render as milestone rows, kept in the `Milestones` view. */
export const MILESTONES = new Set([
  'check_started',
  'check_result',
  'review_rejected',
  'review_verdict',
  'review_decision',
  'published',
  'work_shown',
  'plan_artifact',
  'work_closed',
  'forge_follow',
])

/** Kinds the boot block gathers. */
export const BOOT = new Set([
  'scheduled_start',
  'worktree',
  'placement',
  'workspace_prepared',
  'orientation',
  'session_started',
])

export type Item =
  | { type: 'boot'; events: Event[]; at_ms: number }
  | { type: 'turn'; n: number; id: string; at_ms: number; summary: TurnSummary | null }
  | { type: 'entry'; entry: LogEntry; at_ms: number; report: boolean; turn: number }
  | { type: 'ask'; ask: Ask; at_ms: number; turn: number }
  | { type: 'gap'; gap: Gap; at_ms: number }

function entryAt(entry: LogEntry): number {
  return entry.event?.at_ms ?? entry.tools?.[0]?.call.at_ms ?? 0
}

function entryEnd(entry: LogEntry): number {
  if (entry.kind === 'tools') {
    const ends = entry.tools!.map((t) => t.result?.at_ms ?? t.call.at_ms)
    return Math.max(...ends)
  }
  return entry.event?.at_ms ?? 0
}

/// The cumulative cost the session had reached by `at`, from its `usage`
/// records; null before the first.
function costBy(events: Event[], at: number): number | null {
  let cost: number | null = null
  for (const e of events) {
    if (e.at_ms > at) break
    if (e.kind === 'usage' && num(e.payload.cost_usd) !== null) cost = num(e.payload.cost_usd)
  }
  return cost
}

/// The transcript's rows in order. `entries` is `groupLog`'s output over
/// `events`. Turn headers go before each prompt that starts a turn; a
/// `turn_end` adds its chips to its header and draws no row; the boot
/// records before the first prompt are one block; the four records of an
/// ask are one card at the first; a `candidate_verified` folds into its
/// check's row; and a gap row goes between rows two minutes or more apart.
export function timeline(entries: LogEntry[], events: Event[]): Item[] {
  const asks = joinAsks(events)
  const anchors = new Map<number, Ask>()
  const joined = new Set<number>()
  for (const ask of asks.values()) {
    const anchor = askAnchor(ask)
    if (anchor) anchors.set(anchor.seq, ask)
    for (const e of [ask.refused, ask.request, ask.answer, ask.expired]) if (e && e !== anchor) joined.add(e.seq)
  }
  // A message is the turn's report when nothing but calls, silence and
  // records the log does not draw stand between it and the turn's end.
  const reports = new Set<number>()
  let lastMessage: number | null = null
  for (const entry of entries) {
    const e = entry.event
    if (entry.kind === 'tools') continue
    if (e?.kind === 'message') lastMessage = e.seq
    else if (e?.kind === 'turn_end') {
      if (lastMessage !== null) reports.add(lastMessage)
      lastMessage = null
    } else if (e?.kind === 'user_prompt') lastMessage = null
  }

  const out: Item[] = []
  let boot: Extract<Item, { type: 'boot' }> | null = null
  let prompted = false
  let firstRunning = true
  let turn = 0
  let header: Extract<Item, { type: 'turn' }> | null = null
  let lastEnd = 0
  let costBefore: number | null = null
  const push = (item: Item, start: number, end: number) => {
    const gap = gapBetween(events, lastEnd, start)
    if (gap) out.push({ type: 'gap', gap, at_ms: lastEnd })
    out.push(item)
    if (end > 0) lastEnd = end
  }
  for (const entry of entries) {
    const e = entry.event
    if (e && joined.has(e.seq)) continue
    if (e?.kind === 'candidate_verified') continue
    if (e && !prompted && (BOOT.has(e.kind) || (e.kind === 'state' && e.payload.state === 'running' && firstRunning))) {
      if (e.kind === 'state') firstRunning = false
      if (!boot) {
        boot = { type: 'boot', events: [], at_ms: e.at_ms }
        push(boot, e.at_ms, e.at_ms)
      }
      boot.events.push(e)
      lastEnd = Math.max(lastEnd, e.at_ms)
      continue
    }
    if (e?.kind === 'user_prompt') {
      prompted = true
      // A prompt opens a turn; one recorded while a turn is open does not.
      if (!header || header.summary !== null) {
        turn += 1
        costBefore = costBy(events, e.at_ms)
        header = { type: 'turn', n: turn, id: `turn-${turn}`, at_ms: e.at_ms, summary: null }
        push(header, e.at_ms, e.at_ms)
      }
    }
    if (e?.kind === 'turn_end') {
      if (header && header.summary === null) {
        const after = costBy(events, e.at_ms)
        header.summary = turnSummary(e, header.at_ms, costBefore ?? (after !== null ? 0 : null), after)
      }
      lastEnd = Math.max(lastEnd, e.at_ms)
      continue
    }
    const ask = e ? anchors.get(e.seq) : undefined
    if (ask) {
      push({ type: 'ask', ask, at_ms: ask.at_ms, turn }, ask.at_ms, ask.at_ms)
      continue
    }
    push({ type: 'entry', entry, at_ms: entryAt(entry), report: !!e && reports.has(e.seq), turn }, entryAt(entry), entryEnd(entry))
  }
  return out
}

/// The `candidate_verified` for a check result, folded into its row.
export function verifiedFor(events: Event[], result: Event): Event | undefined {
  const candidate = str(result.payload.candidate_id)
  return events.find((e) => e.kind === 'candidate_verified' && (!candidate || str(e.payload.candidate_id) === candidate) && e.seq > result.seq)
}

/** What the live strip under a running transcript counts. */
export interface LiveStatus {
  turn: number
  ms: number
  chips: RunChip[]
  asks: number
}

/// The open turn's number, how long it has run, its calls by kind, and how
/// many asks are still pending; null when no turn is open.
export function liveStatus(items: Item[], now: number): LiveStatus | null {
  let header: Extract<Item, { type: 'turn' }> | null = null
  let tools: ToolEntry[] = []
  let asks = 0
  for (const item of items) {
    if (item.type === 'turn') {
      header = item
      tools = []
    } else if (item.type === 'entry' && item.entry.kind === 'tools') tools.push(...item.entry.tools!)
    if (item.type === 'ask' && item.ask.state === 'pending') asks += 1
  }
  if (!header || header.summary !== null) return null
  return { turn: header.n, ms: Math.max(0, now - header.at_ms), chips: runChips(tools).chips, asks }
}

/// The first sentence of a prompt the node wrote, for its folded line.
export function firstSentence(text: string, max = 160): string {
  const t = text.trim().split('\n')[0].trim()
  const m = /^(.*?[.!?])(\s|$)/.exec(t)
  const s = m ? m[1] : t
  return s.length > max ? `${s.slice(0, max - 1)}…` : s
}

/// A thought as a header and what is under it. A reasoning summary opens
/// with a bold title (`**Adding a test**`), which heads it; a thought without
/// one is headed by its first sentence and keeps its whole text beneath. An
/// empty `body` means the header is all there is.
export function thoughtParts(text: string): { title: string; body: string } {
  const titled = /^\s*\*\*([^*\n]+?)\*\*[ \t]*(?:\n|$)([\s\S]*)$/.exec(text)
  if (titled) return { title: titled[1].trim(), body: titled[2].trim() }
  const whole = text.trim()
  const title = firstSentence(whole)
  return { title, body: title === whole ? '' : whole }
}

/// Whether a prompt is the operator's own words: one the node wrote says
/// so in `origin`. A record from before the node said so has none.
export function operatorPrompt(e: Event): boolean {
  const origin = str(e.payload.origin)
  return !origin || origin === 'operator'
}

export type Tone = 'acc' | 'ok' | 'wait' | 'crit' | 'dim' | 'ink'

/** One line of the outline rail. */
export interface OutlineLine {
  at_ms: number
  glyph: string
  tone: Tone
  text: string
  /** The id of the row it jumps to. */
  target: string
  turn: boolean
}

export function rowId(e: Event): string {
  return `row-${e.seq}`
}

export function callId(t: ToolEntry): string {
  return `call-${t.call.seq}`
}

/// What a milestone row is called in the outline.
function milestoneText(e: Event): string {
  const p = e.payload
  switch (e.kind) {
    case 'check_started':
      return 'submitted · checks started'
    case 'check_result':
      return `${str(p.command) || 'check'} ${p.ok === true ? 'passed' : 'failed'}`
    case 'review_rejected':
      return 'submission refused'
    case 'review_verdict':
      return `AI reviewer · ${str(p.verdict) || 'verdict'}`
    case 'review_decision':
      return `you ${str(p.decision) === 'revise' ? 'sent it back' : str(p.decision) || 'decided'}`
    case 'published':
      return 'published'
    case 'work_shown':
      return `shown · ${str(p.title)}`
    case 'plan_artifact':
      return 'plan written'
    case 'work_closed':
      return 'work closed'
    case 'forge_follow': {
      const snap = (p.snapshot && typeof p.snapshot === 'object' ? p.snapshot : {}) as Record<string, unknown>
      return merged(p) ? 'merged' : 'on the forge'
    }
    default:
      return e.kind.replace(/_/g, ' ')
  }
}

/// A milestone's icon and colour, for its row and its outline line.
export function milestoneLook(e: Event): { glyph: string; tone: Tone; wash: '' | 'ok' | 'crit' | 'run' | 'wait' } {
  const p = e.payload
  switch (e.kind) {
    case 'check_started':
      return { glyph: ICON.submitted, tone: 'acc', wash: 'run' }
    case 'check_result':
      return p.ok === true ? { glyph: ICON.check, tone: 'ok', wash: 'ok' } : { glyph: ICON.check, tone: 'crit', wash: 'crit' }
    case 'review_rejected':
      return { glyph: ICON.failed, tone: 'crit', wash: 'crit' }
    case 'review_verdict': {
      const v = str(p.verdict).toLowerCase()
      return /approve|pass|lgtm/.test(v) ? { glyph: ICON.thought_or_model, tone: 'ok', wash: 'ok' } : { glyph: ICON.thought_or_model, tone: 'wait', wash: '' }
    }
    case 'review_decision': {
      const d = str(p.decision)
      if (d === 'approved' || str(p.reconciled)) return { glyph: ICON.operator, tone: 'ok', wash: 'ok' }
      if (d === 'rejected') return { glyph: ICON.operator, tone: 'crit', wash: 'crit' }
      return { glyph: ICON.operator, tone: 'wait', wash: '' }
    }
    case 'published':
      return { glyph: ICON.pull_request, tone: 'ok', wash: 'ok' }
    case 'work_shown':
      return { glyph: ICON.shown_work, tone: 'dim', wash: '' }
    case 'plan_artifact':
      return { glyph: ICON.plan_update, tone: 'ok', wash: 'ok' }
    case 'work_closed':
      return { glyph: ICON.closed, tone: 'dim', wash: '' }
    case 'forge_follow': {
      const snap = (p.snapshot && typeof p.snapshot === 'object' ? p.snapshot : {}) as Record<string, unknown>
      if (merged(p)) return { glyph: ICON.merged, tone: 'ok', wash: 'ok' }
      if (Object.values(forgeChecks(p)).includes('failed')) return { glyph: ICON.forge, tone: 'crit', wash: 'crit' }
      return { glyph: ICON.forge, tone: 'dim', wash: '' }
    }
    default:
      return { glyph: '', tone: 'dim', wash: '' }
  }
}

/// Whether a `forge_follow` says its request merged.
function merged(p: Record<string, unknown>): boolean {
  const snap = (p.snapshot && typeof p.snapshot === 'object' ? p.snapshot : {}) as Record<string, unknown>
  return str(snap.state) === 'merged' || (Array.isArray(p.changes) && p.changes.includes('merged'))
}

/// A `forge_follow`'s checks, name to `passed`, `failed` or `pending`.
export function forgeChecks(p: Record<string, unknown>): Record<string, string> {
  const snap = (p.snapshot && typeof p.snapshot === 'object' ? p.snapshot : {}) as Record<string, unknown>
  const checks = snap.checks && typeof snap.checks === 'object' ? (snap.checks as Record<string, unknown>) : {}
  return Object.fromEntries(Object.entries(checks).map(([k, v]) => [k, str(v)]))
}

/// The jump list beside the transcript: each turn, ask, new file, failed
/// call and milestone, in order.
export function outline(items: Item[]): OutlineLine[] {
  const out: OutlineLine[] = []
  for (const item of items) {
    if (item.type === 'turn') {
      const span = item.summary?.ms != null ? ` · ${formatSpan(item.summary.ms)}` : ''
      out.push({ at_ms: item.at_ms, glyph: ICON.fold_open, tone: 'ink', text: `turn ${item.n}${span}`, target: item.id, turn: true })
    } else if (item.type === 'ask') {
      const a = item.ask
      const what = str(a.refused?.payload.host) || str(a.request?.payload.title) || 'permission'
      const settled = a.answer ?? a.expired
      const how = a.state === 'pending' ? 'waiting on you' : settled ? `waited ${formatSpan(settled.at_ms - a.at_ms)}` : a.state
      const anchor = askAnchor(a)
      out.push({
        at_ms: a.at_ms,
        glyph: ICON.ask,
        tone: a.state === 'pending' ? 'wait' : a.state === 'allowed' ? 'ok' : 'crit',
        text: `${what} asked · ${how}`,
        target: anchor ? rowId(anchor) : '',
        turn: false,
      })
    } else if (item.type === 'entry' && item.entry.kind === 'tools') {
      for (const t of item.entry.tools!) {
        const failed = callState(t) === 'failed'
        const write = callIcon(t) === 'write'
        if (!failed && !write) continue
        const input = (t.call.payload.raw_input ?? {}) as Record<string, unknown>
        const path = str(input.file_path) || str(input.path) || str(t.call.payload.title)
        const lines = writtenLines(t)
        out.push({
          at_ms: t.call.at_ms,
          glyph: failed ? ICON.failed : CALL_ICON.write,
          tone: failed ? 'crit' : 'acc',
          text: failed ? `${str(t.call.payload.title) || 'call'} failed` : `${path.split('/').slice(-2).join('/')}${lines !== null ? ` +${lines}` : ''}`,
          target: callId(t),
          turn: false,
        })
      }
    } else if (item.type === 'entry' && item.entry.event && MILESTONES.has(item.entry.event.kind)) {
      const e = item.entry.event
      if (e.kind === 'forge_follow' && !(Array.isArray(e.payload.changes) && e.payload.changes.length)) continue
      const look = milestoneLook(e)
      out.push({ at_ms: e.at_ms, glyph: look.glyph, tone: look.tone, text: milestoneText(e), target: rowId(e), turn: false })
    } else if (item.type === 'entry' && item.report && item.entry.event) {
      out.push({ at_ms: item.entry.event.at_ms, glyph: ICON.report_message, tone: 'acc', text: 'report', target: rowId(item.entry.event), turn: false })
    }
  }
  return out
}
