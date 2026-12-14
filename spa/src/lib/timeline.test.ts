import { expect, test } from 'bun:test'

import { formatTokens } from './format'
import { groupLog } from './log'
import {
  askOutcome,
  callIcon,
  commandSegments,
  firstSentence,
  formatElapsed,
  gapBetween,
  gapText,
  joinAsks,
  liveStatus,
  operatorPrompt,
  outline,
  runChips,
  sessionStart,
  thoughtParts,
  timeByState,
  timeline,
  timeTotals,
  turnChips,
  turnSummary,
  underFold,
  writtenLines,
} from './timeline'
import type { Event } from './types'

const T0 = 1_790_000_000_000
let seq = 0
function ev(kind: string, payload: Record<string, unknown>, at: number, ref: string | null = null): Event {
  seq += 1
  return { seq, node_id: 'n', session_id: 's', kind, ref_id: ref, payload, at_ms: T0 + at, mono_ms: seq }
}

function call(id: string, title: string, kind: string, input: Record<string, unknown>, at: number, ms?: number, failed = false): Event[] {
  const out = [ev('tool_call', { title, kind, raw_input: input }, at, id)]
  if (ms !== undefined) out.push(ev('tool_result', { status: failed ? 'failed' : 'completed', output: JSON.stringify(failed ? 'error: boom' : 'ok') }, at + ms, id))
  return out
}

test('elapsed time reads m:ss, then h:mm:ss past the hour', () => {
  expect(formatElapsed(0)).toBe('0:00')
  expect(formatElapsed(7_900)).toBe('0:07')
  expect(formatElapsed(12 * 60_000 + 40_000)).toBe('12:40')
  expect(formatElapsed(3_600_000 + 2 * 60_000 + 19_000)).toBe('1:02:19')
  expect(formatElapsed(-5_000)).toBe('0:00')
})

test("the clock starts at the session's start, else its first event", () => {
  expect(sessionStart([ev('worktree', {}, 0), ev('session_started', {}, 4_000)])).toBe(T0 + 4_000)
  expect(sessionStart([ev('worktree', {}, 1_000)])).toBe(T0 + 1_000)
  expect(sessionStart([])).toBe(0)
})

test('a shell command splits into heads, the rest, and the operators between them', () => {
  const segs = commandSegments('ls node/src && wc -l x | grep -v "a && b" ; cat CLAUDE.md')
  expect(segs.filter((s) => s.tone === 'head').map((s) => s.text)).toEqual(['ls', 'wc', 'grep', 'cat'])
  expect(segs.filter((s) => s.tone === 'op').map((s) => s.text)).toEqual(['&&', '|', ';'])
  // Nothing is lost: the segments put back together are the command.
  expect(segs.map((s) => s.text).join('')).toBe('ls node/src && wc -l x | grep -v "a && b" ; cat CLAUDE.md')
  expect(commandSegments('cargo test || true')[0]).toEqual({ text: 'cargo', tone: 'head' })
})

test("a run's chips count each kind in the order it first appears, and its failures", () => {
  const tools = groupLog([
    ...call('a', 'mcp__tracon__doc_read', 'read', { slug: 'x' }, 0, 10),
    ...call('b', 'Bash', 'execute', { command: 'ls' }, 100, 10),
    ...call('c', 'Read', 'read', { file_path: '/a' }, 200, 10),
    ...call('d', 'Bash', 'execute', { command: 'false' }, 300, 10, true),
    ...call('e', 'Write', 'edit', { file_path: '/b', content: 'one\ntwo\nthree\n' }, 400, 10),
    ...call('f', 'mcp__probe__ping', 'other', {}, 500, 10),
    ...call('g', 'TodoWrite', 'other', {}, 600, 10),
  ])[0].tools!
  const { chips, failed } = runChips(tools)
  expect(chips.map((c) => [c.icon, c.count])).toEqual([
    ['node', 1],
    ['execute', 2],
    ['read', 1],
    ['write', 1],
    ['mcp', 1],
    ['plan', 1],
  ])
  expect(failed).toBe(1)
  expect(writtenLines(tools[4])).toBe(3)
  expect(writtenLines(tools[0])).toBeNull()
  // Folded, the run keeps what failed and each new file in view.
  expect(underFold(tools, new Set()).map((t) => t.call.ref_id)).toEqual(['d', 'e'])
  expect(underFold(tools, new Set([tools[1]])).map((t) => t.call.ref_id)).toEqual(['b', 'd', 'e'])
  expect(callIcon(tools[0])).toBe('node')
})

test("a turn's header says how long it took, what it read and wrote, and what it cost", () => {
  const end = ev('turn_end', { stop_reason: 'end_turn', usage: { output_tokens: 94_800, total_tokens: 23_200_000, cached_read_tokens: 21_808_000 } }, 3_089_000)
  const s = turnSummary(end, T0, 0, 12.6)
  expect(s.ms).toBe(3_089_000)
  expect(s.cached).toBeCloseTo(0.94)
  expect(turnChips(s)).toEqual(['51m 29s', `${formatTokens(94_800)} out`, `${formatTokens(23_200_000)} in · 94% cached`, '$12.60'])
  const cold = turnSummary(ev('turn_end', { usage: { output_tokens: 190, total_tokens: 329_000, cached_read_tokens: 0 } }, 4_000), T0, 12.6, 14.25)
  expect(turnChips(cold)).toEqual(['4.0s', '190 out', `${formatTokens(329_000)} in · cold cache`, '$1.65'])
  // A cost the log cannot say is left out, not shown as nothing.
  expect(turnChips(turnSummary(end, T0, null, null))).not.toContain('$0.00')
})

test('an egress refusal, its request and its answer are one ask', () => {
  const refused = ev('egress_refused', { host: 'raw.githubusercontent.com', approval_id: 'ap-1' }, 25_000)
  const request = ev('permission_request', { approval_id: 'ap-1', permission_id: 'ap-1', title: 'Reach raw.githubusercontent.com' }, 25_100, 'ap-1')
  const answer = ev('permission_answer', { approval_id: 'ap-1', permission_id: 'ap-1', option_id: 'allow_always', decided_by: 'operator', state: 'running' }, 323_000, 'ap-1')
  const harness = ev('permission_request', { permission_id: 'p-2', title: 'Run rm' }, 400_000, 'p-2')
  const expired = ev('permission_expired', { permission_id: 'p-2', reason: 'denied: unanswered' }, 460_000, 'p-2')
  const pending = ev('permission_request', { permission_id: 'p-3', title: 'Edit x' }, 500_000, 'p-3')
  const asks = joinAsks([refused, request, answer, harness, expired, pending])
  expect([...asks.keys()]).toEqual(['ap-1', 'p-2', 'p-3'])
  const a = asks.get('ap-1')!
  expect(a.refused).toBe(refused)
  expect(a.request).toBe(request)
  expect(a.state).toBe('allowed')
  expect(askOutcome(a)).toBe('allow always · by you · waited 4m 58s')
  expect(asks.get('p-2')!.state).toBe('denied')
  expect(askOutcome(asks.get('p-2')!)).toBe('denied: unanswered · waited 1m')
  expect(asks.get('p-3')!.state).toBe('pending')
  // The answer and the request draw no rows of their own: the card is at the refusal.
  const items = timeline(groupLog([refused, request, answer]), [refused, request, answer])
  expect(items.map((i) => i.type)).toEqual(['ask'])
})

test('a rejected answer is a denial', () => {
  const asks = joinAsks([
    ev('permission_request', { approval_id: 'ap-9', permission_id: 'ap-9' }, 0, 'ap-9'),
    ev('permission_answer', { approval_id: 'ap-9', permission_id: 'ap-9', option_id: 'reject', state: 'rejected', decided_by: 'plugin:workboard' }, 1_000, 'ap-9'),
  ])
  expect(asks.get('ap-9')!.state).toBe('denied')
  expect(askOutcome(asks.get('ap-9')!)).toBe('reject · by plugin workboard · waited 1.0s')
})

test('a gap of two minutes or more is named, as a wait on the operator when it was one', () => {
  const events = [ev('state', { state: 'running' }, 0), ev('state', { state: 'waiting_on_you' }, 60_000), ev('state', { state: 'running' }, 30 * 60_000)]
  expect(gapBetween(events, T0 + 10_000, T0 + 100_000)).toBeNull()
  expect(gapBetween(events, T0 + 10_000, T0 + 130_000)).toEqual({ ms: 120_000, waiting: false })
  const wait = gapBetween(events, T0 + 60_000, T0 + 23 * 60_000 + 71_000)!
  expect(wait.waiting).toBe(true)
  expect(gapText(wait)).toBe('waiting on you · 23m 11s')
})

test('where the time went, by state, with neighbours of one kind merged', () => {
  const events = [
    ev('state', { state: 'running' }, 0),
    ev('state', { state: 'waiting_on_check' }, 50_000),
    ev('state', { state: 'queued_for_check' }, 60_000),
    ev('state', { state: 'waiting_on_you' }, 70_000),
    ev('state', { state: 'running' }, 100_000),
    ev('state', { state: 'closed' }, 130_000),
  ]
  const spans = timeByState(events, T0 + 200_000)
  expect(spans).toEqual([
    { bucket: 'running', ms: 50_000 },
    { bucket: 'other', ms: 20_000 },
    { bucket: 'waiting', ms: 30_000 },
    { bucket: 'running', ms: 30_000 },
  ])
  expect(timeTotals(spans)).toEqual({ running: 80_000, waiting: 30_000, other: 20_000 })
})

test('the transcript is turns with headers, the boot records in one block, and gaps between', () => {
  const events = [
    ev('worktree', { source: 'snapshot' }, 0),
    ev('session_started', { model: 'm', phase: 'execute' }, 1_000),
    ev('state', { state: 'running' }, 1_000),
    ev('orientation', { chars: 100 }, 1_500),
    ev('user_prompt', { text: 'go', origin: 'kickoff' }, 2_000),
    ev('message', { text: 'Reading.' }, 3_000),
    ...call('a', 'Bash', 'execute', { command: 'ls' }, 4_000, 100),
    ev('usage', { cost_usd: 1.5 }, 5_000),
    ev('message', { text: 'Done: here is what changed.' }, 6_000),
    ev('turn_end', { stop_reason: 'end_turn', usage: { total_tokens: 1000, output_tokens: 10, cached_read_tokens: 0 } }, 7_000),
    ev('state', { state: 'waiting_on_you' }, 7_000),
    ev('user_prompt', { text: 'The operator has decided something you were waiting on. Each result below.', origin: 'node' }, 600_000),
    ev('usage', { cost_usd: 2 }, 601_000),
    ev('turn_end', { stop_reason: 'end_turn', usage: { total_tokens: 500 } }, 602_000),
  ]
  const items = timeline(groupLog(events), events)
  expect(items.map((i) => (i.type === 'entry' ? (i.entry.event?.kind ?? 'tools') : i.type))).toEqual([
    'boot',
    'turn',
    'user_prompt',
    'message',
    'tools',
    'message',
    'state',
    'gap',
    'turn',
    'user_prompt',
  ])
  const boot = items[0]
  expect(boot.type === 'boot' && boot.events.map((e) => e.kind)).toEqual(['worktree', 'session_started', 'state', 'orientation'])
  const turns = items.filter((i) => i.type === 'turn')
  expect(turns.map((t) => t.type === 'turn' && [t.n, t.summary?.cost])).toEqual([
    [1, 1.5],
    [2, 0.5],
  ])
  // The last message before the turn's end is its report; the one before is a note.
  const messages = items.filter((i) => i.type === 'entry' && i.entry.event?.kind === 'message')
  expect(messages.map((m) => m.type === 'entry' && m.report)).toEqual([false, true])
  const gap = items.find((i) => i.type === 'gap')
  expect(gap?.type === 'gap' && gap.gap.waiting).toBe(true)
  // The outline jumps to each turn and the report.
  expect(outline(items).map((l) => l.text)).toEqual(['turn 1 · 5.0s', 'report', 'turn 2 · 2.0s'])
  // Nothing is live once every turn has ended.
  expect(liveStatus(items, T0 + 700_000)).toBeNull()
})

test('the live strip counts the open turn and the asks still waiting', () => {
  const events = [
    ev('user_prompt', { text: 'go' }, 0),
    ...call('a', 'Bash', 'execute', { command: 'ls' }, 1_000, 100),
    ...call('b', 'Read', 'read', { file_path: '/x' }, 2_000),
    ev('permission_request', { permission_id: 'p-1', title: 'Run' }, 3_000, 'p-1'),
  ]
  const live = liveStatus(timeline(groupLog(events), events), T0 + 31_000)!
  expect(live.turn).toBe(1)
  expect(live.ms).toBe(31_000)
  expect(live.chips.map((c) => [c.icon, c.count])).toEqual([
    ['execute', 1],
    ['read', 1],
  ])
  expect(live.asks).toBe(1)
})

test("a prompt the node wrote is the node's, and one with no origin is the operator's", () => {
  expect(operatorPrompt(ev('user_prompt', { text: 'hi' }, 0))).toBe(true)
  expect(operatorPrompt(ev('user_prompt', { text: 'hi', origin: 'node' }, 0))).toBe(false)
  expect(operatorPrompt(ev('user_prompt', { text: 'hi', origin: 'kickoff' }, 0))).toBe(false)
  expect(firstSentence('An AI reviewer has given its verdict on a review you are waiting on. It is advisory.')).toBe(
    'An AI reviewer has given its verdict on a review you are waiting on.',
  )
  expect(firstSentence('no stop here\nsecond line')).toBe('no stop here')
})

test('a thought is headed by its bold title, or else its first sentence', () => {
  expect(thoughtParts('**Tracing the loader**\n\nThe frame build raises first.\n\n')).toEqual({
    title: 'Tracing the loader',
    body: 'The frame build raises first.',
  })
  // A summary that is only its title has nothing to fold.
  expect(thoughtParts('**Adding empty-sheet test**\n\n')).toEqual({ title: 'Adding empty-sheet test', body: '' })
  // Later parts stay in the body, titles and all.
  expect(thoughtParts('**One**\n\nfirst\n\n**Two**\n\nsecond')).toEqual({ title: 'One', body: 'first\n\n**Two**\n\nsecond' })
  // No title: the first sentence heads it and the whole text is kept.
  expect(thoughtParts('The fixture needs a sheet. It has no cells.')).toEqual({
    title: 'The fixture needs a sheet.',
    body: 'The fixture needs a sheet. It has no cells.',
  })
  expect(thoughtParts('One line only')).toEqual({ title: 'One line only', body: '' })
  // Bold that does not open the thought is not a title.
  expect(thoughtParts('Reading **ingest.py** first.').title).toBe('Reading **ingest.py** first.')
})
