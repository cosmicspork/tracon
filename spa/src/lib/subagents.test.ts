import { expect, test } from 'bun:test'
import { groupLog } from './log'
import { eventsOf, readOnlyReason, subagentLine, subagentsOf, subagentTotal } from './subagents'
import type { Event } from './types'

let seq = 0
function ev(kind: string, ref_id: string | null = null, payload: Record<string, unknown> = {}, at_ms = 0): Event {
  seq += 1
  return { seq, node_id: 'n', session_id: 's', kind, ref_id, payload, at_ms, mono_ms: seq }
}

const standing = (status: string, requests: number, at: number, extra: Record<string, unknown> = {}) =>
  ev(
    'subagent',
    null,
    {
      id: 'toolu_a',
      name: 'Find the ledger',
      agent_type: 'Explore',
      model: 'claude-haiku-5-5',
      parent_tool_call_id: 'toolu_a',
      status,
      last_activity: 'Grep',
      usage: { input_tokens: 600, output_tokens: 40, cached_read_tokens: 2000, requests, cost_usd: null },
      ...extra,
    },
    at,
  )

test('each sub-agent is how it last stood, from when it started', () => {
  const list = subagentsOf([
    standing('working', 1, 1_000),
    ev('tool_call', 'c2', { title: 'read' }),
    standing('done', 2, 5_000),
    ev('subagent', null, { id: 'c9', parent_tool_call_id: 'c9', status: 'failed', usage: { input_tokens: 10, output_tokens: 5, requests: 1, cost_usd: 0.002 } }, 6_000),
  ])
  expect(list.map((s) => [s.id, s.status, s.started_ms, s.updated_ms])).toEqual([
    ['toolu_a', 'done', 1_000, 5_000],
    ['c9', 'failed', 6_000, 6_000],
  ])
  // A harness that names no type or model still reads as something.
  expect(list[1].agent_type).toBe('subagent')
  expect(list[1].model).toBe(null)
  expect(subagentTotal(list)).toEqual({ tokens: 655, requests: 3, cost: 0.002 })
})

test('the line under its call says who, what kind, how it stands, and what it spent', () => {
  const [s] = subagentsOf([standing('working', 2, 0)])
  expect(subagentLine(s)).toBe('Find the ledger · Explore · working · last Grep · 640 tokens · 2 requests')
})

test('the call that started a sub-agent carries it, and its updates are no lines of their own', () => {
  const log = groupLog([
    ev('tool_call', 'toolu_a', { title: 'Agent' }),
    standing('working', 1, 0),
    ev('tool_call', 'toolu_s1', { title: 'Grep', parent: 'toolu_a' }),
    ev('tool_result', 'toolu_s1', { status: 'completed' }),
    standing('done', 2, 0),
    ev('tool_result', 'toolu_a', { status: 'completed' }),
  ])
  expect(log.map((e) => e.kind)).toEqual(['tools'])
  const [spawn] = log[0].tools!
  expect(spawn.subagent?.status).toBe('done')
  expect(spawn.subagent?.usage.requests).toBe(2)
  expect(spawn.children?.[0].tools?.map((t) => [t.call.ref_id, t.result?.payload.status])).toEqual([['toolu_s1', 'completed']])
})

test("one sub-agent's own transcript is its calls, asks and their results", () => {
  const events = [
    ev('tool_call', 'c1', { title: 'subagent: look' }),
    ev('tool_call', 'c1/a', { title: '[look] read', parent: 'c1' }),
    ev('permission_request', 'p1', { title: '[look] shell', parent: 'c1' }),
    ev('tool_result', 'c1/a', { status: 'completed' }),
    ev('tool_call', 'c2', { title: 'read' }),
    ev('tool_call', 'c3/a', { title: 'other', parent: 'c3' }),
    // Claude Code's: an id of its own, its result known by it.
    ev('tool_call', 'toolu_s1', { title: 'Grep', parent: 'c1' }),
    ev('tool_result', 'toolu_s1', { status: 'completed' }),
  ]
  expect(eventsOf(events, 'c1').map((e) => e.ref_id)).toEqual(['c1/a', 'p1', 'c1/a', 'toolu_s1', 'toolu_s1'])
})

test('only a harness that keeps its sub-agents to itself says the view is read-only', () => {
  expect(readOnlyReason('claude')).toContain('read here but not messaged')
  expect(readOnlyReason('native')).toBe(null)
})
