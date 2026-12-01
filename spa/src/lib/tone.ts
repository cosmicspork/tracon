import type { Session } from './types'
import { ICON } from './icons'

export type Tone = 'wait' | 'crit' | 'run' | 'ok' | 'dim'

// The colour a session's row carries. Amber is waiting on you and red is
// failure; an ended session is green only when its work landed. One the
// operator stopped, carried on elsewhere, or lost to a restart or an
// exhausted provider ended without failing and without finishing, so it
// takes the quiet treatment rather than claiming either.
export function sessionTone(session: Pick<Session, 'state' | 'end_reason'>): Tone {
  switch (session.state) {
    case 'waiting_on_you':
    case 'paused':
      return 'wait'
    case 'failed':
    case 'killed_budget':
      return 'crit'
    case 'closed':
      switch (session.end_reason) {
        case 'error':
        case 'incompatible':
        case 'harness_died':
        case 'budget':
          return 'crit'
        case 'killed_user':
        case 'detached':
        case 'continued':
        case 'moved':
        case 'node_restart':
        case 'provider_exhausted':
          return 'dim'
        default:
          return 'ok'
      }
    default:
      return 'run'
  }
}

/**
 * The icon a session's row carries in the gutter, by where it stands: an
 * hourglass while it waits on you, a ring while it runs, the merge mark for
 * work that landed, a stop for one that ended otherwise.
 */
export function sessionIcon(session: Pick<Session, 'state' | 'end_reason' | 'phase'>): string {
  switch (session.state) {
    case 'waiting_on_you':
    case 'paused':
      return ICON.waiting
    case 'failed':
    case 'killed_budget':
      return ICON.failed
    case 'closed':
      if (session.end_reason === 'phase_done') return session.phase === 'plan' ? ICON.plan_update : ICON.merged
      return sessionTone(session) === 'crit' ? ICON.failed : ICON.closed
    case 'suspended':
      return ICON.merged
    default:
      return ICON.ring_or_spinner
  }
}

/** How much of the budget is spent, 0..100, for the row's meter; null with no budget. */
export function meterShare(used: number, budget: number): number | null {
  if (budget <= 0) return null
  return Math.max(0, Math.min(100, Math.round((used / budget) * 100)))
}
