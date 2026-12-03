// A session's sub-agents, as the node records them: one `subagent` event each
// time one's status changes, and every few seconds while it works. The latest
// of each is how it stands; the roster, the line under the call that started
// it, and the one-sub-agent view are all drawn from these.

import { formatTokens } from './format'
import type { Event } from './types'

export interface SubagentUsage {
  input_tokens: number
  output_tokens: number
  cached_read_tokens: number
  requests: number
  cost_usd: number | null
}

export interface Subagent {
  id: string
  name: string
  agent_type: string
  model: string | null
  /** The call that started it, which its own calls nest under. */
  parent: string
  status: string
  last_activity: string | null
  usage: SubagentUsage
  started_ms: number
  updated_ms: number
}

const num = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? v : 0)
const str = (v: unknown) => (typeof v === 'string' && v ? v : null)

/// One `subagent` event read as how its sub-agent then stood.
export function subagentOf(e: Event, started_ms: number = e.at_ms): Subagent | null {
  if (e.kind !== 'subagent') return null
  const p = e.payload
  const id = str(p.id)
  if (!id) return null
  const u = (p.usage ?? {}) as Record<string, unknown>
  return {
    id,
    name: str(p.name) ?? 'sub-agent',
    agent_type: str(p.agent_type) ?? 'subagent',
    model: str(p.model),
    parent: str(p.parent_tool_call_id) ?? id,
    status: str(p.status) ?? 'working',
    last_activity: str(p.last_activity),
    usage: {
      input_tokens: num(u.input_tokens),
      output_tokens: num(u.output_tokens),
      cached_read_tokens: num(u.cached_read_tokens),
      requests: num(u.requests),
      cost_usd: typeof u.cost_usd === 'number' ? u.cost_usd : null,
    },
    started_ms,
    updated_ms: e.at_ms,
  }
}

/// Each sub-agent as it last stood, in the order they started.
export function subagentsOf(events: Event[]): Subagent[] {
  const out = new Map<string, Subagent>()
  for (const e of events) {
    if (e.kind !== 'subagent') continue
    const id = str(e.payload.id)
    const now = subagentOf(e, (id && out.get(id)?.started_ms) || e.at_ms)
    if (now) out.set(now.id, now)
  }
  return [...out.values()]
}

/// The tokens a sub-agent was charged for: what it sent fresh and what it
/// wrote. What it read back from the cache is shown apart.
export const subagentTokens = (s: Subagent) => s.usage.input_tokens + s.usage.output_tokens

export interface SubagentSpend {
  tokens: number
  requests: number
  cost: number | null
}

/// What every sub-agent of the session spent between them.
export function subagentTotal(list: Subagent[]): SubagentSpend {
  let tokens = 0
  let requests = 0
  let cost: number | null = null
  for (const s of list) {
    tokens += subagentTokens(s)
    requests += s.usage.requests
    if (s.usage.cost_usd !== null) cost = (cost ?? 0) + s.usage.cost_usd
  }
  return { tokens, requests, cost }
}

/// The tone a status reads in.
export function statusTone(status: string): 'acc' | 'ok' | 'crit' | 'dim' | 'wait' {
  if (status === 'working') return 'acc'
  if (status === 'done') return 'ok'
  if (status === 'failed') return 'crit'
  if (status === 'parked' || status === 'idle') return 'dim'
  return 'dim'
}

/// Spend in words: tokens, requests, and the cost where it is known.
export function spendWords(spend: SubagentSpend): string {
  const parts = [
    `${formatTokens(spend.tokens)} tokens`,
    `${spend.requests} ${spend.requests === 1 ? 'request' : 'requests'}`,
  ]
  if (spend.cost !== null && spend.cost > 0) parts.push(`$${spend.cost.toFixed(spend.cost < 1 ? 3 : 2)}`)
  return parts.join(' · ')
}

/// One sub-agent's spend.
export const spendOf = (s: Subagent): SubagentSpend => ({
  tokens: subagentTokens(s),
  requests: s.usage.requests,
  cost: s.usage.cost_usd,
})

/// The line under the call that started it, at every density.
export function subagentLine(s: Subagent): string {
  const parts = [s.name, s.agent_type, s.status]
  if (s.last_activity) parts.push(`last ${s.last_activity}`)
  parts.push(spendWords(spendOf(s)))
  return parts.join(' · ')
}

/// The events of one sub-agent alone: its calls, its asks and their
/// answers, which the session's log shows under the call that started it.
export function eventsOf(events: Event[], parent: string): Event[] {
  // Its calls' ids: a result names no parent, and Claude Code's sub-agent
  // calls have ids of their own rather than ones made under the parent's.
  const calls = new Set<string>()
  return events.filter((e) => {
    if (typeof e.payload.parent === 'string' && e.payload.parent === parent) {
      if (e.kind === 'tool_call' && e.ref_id) calls.add(e.ref_id)
      return true
    }
    // What was said to it and by it, and its stop.
    if (e.kind === 'subagent_message') return e.payload.to_id === parent || e.payload.from_id === parent
    if (e.kind === 'subagent_stopped') return e.payload.id === parent
    const id = e.ref_id ?? ''
    return e.kind === 'tool_result' && (id.startsWith(`${parent}/`) || calls.has(id))
  })
}

/// Whether a sub-agent is at work, and so can be stopped.
export const stoppable = (s: Subagent) => s.status === 'working'

/// Why a sub-agent can be read but not spoken to, when that is so.
export function readOnlyReason(harness: string): string | null {
  if (harness === 'claude')
    return 'Claude Code runs its sub-agents inside its own process and takes nothing from outside it, so this one can be read here but not messaged.'
  return null
}
