// A coordinator session and the sessions it started (`session_start`): what
// they have spent and hold against the budget they share, and which sessions
// Home lists under which coordinator.
import { spent } from './budget'
import { isTerminalState } from './queue'
import type { Session, SessionStarter } from './types'

export function isCoordinator(s: Pick<Session, 'phase'>): boolean {
  return s.phase === 'coordinator'
}

/**
 * Against the shared budget, as the node counts it: what ended sessions
 * spent, and for a running one the larger of its spend and its budget.
 */
export function sharedUse(sessions: Session[]): { spent: number; held: number } {
  let used = 0
  let held = 0
  for (const s of sessions) {
    const n = spent(s)
    used += n
    held += isTerminalState(s.state) ? n : Math.max(n, s.budget_tokens)
  }
  return { spent: used, held }
}

/** The coordinator each session was started by, for those a coordinator started. */
export function startedUnder(starters: SessionStarter[], coordinators: Set<string>): Map<string, string> {
  const out = new Map<string, string>()
  for (const s of starters) {
    const id = s.caller.startsWith('session:') ? s.caller.slice('session:'.length) : null
    if (id && coordinators.has(id)) out.set(s.session_id, id)
  }
  return out
}

/**
 * Sessions in their order, each coordinator followed by the sessions it
 * started that are in the list, indented one level; a session whose
 * coordinator is not in the list keeps its place.
 */
export function nestUnder<T extends { id: string }>(rows: T[], parentOf: Map<string, string>): { row: T; depth: 0 | 1 }[] {
  const present = new Set(rows.map((r) => r.id))
  const children = new Map<string, T[]>()
  for (const r of rows) {
    const parent = parentOf.get(r.id)
    if (parent && present.has(parent)) children.set(parent, [...(children.get(parent) ?? []), r])
  }
  const out: { row: T; depth: 0 | 1 }[] = []
  for (const r of rows) {
    const parent = parentOf.get(r.id)
    if (parent && present.has(parent)) continue
    out.push({ row: r, depth: 0 })
    for (const c of children.get(r.id) ?? []) out.push({ row: c, depth: 1 })
  }
  return out
}
