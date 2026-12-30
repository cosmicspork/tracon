// What a session or a task is linked to, and the few actions its page
// offers. Pure, so the wording and the choice of actions are tested once
// rather than read off a screen. Nothing here derives a next step: the
// actions are a small fixed set chosen by the session's state.

import { nameOf } from './names'
import { requestName } from './verdicts'
import type { WorkLinks } from './types'

const ENDED: Record<string, string> = {
  killed_user: 'stopped',
  budget: 'spent its budget',
  harness_exit: 'harness exited',
  item_close: 'task closed',
  phase_done: 'phase done',
  detached: 'detached',
  incompatible: 'harness incompatible',
  node_restart: 'node restarted',
  provider_exhausted: 'provider exhausted',
  harness_died: 'harness died',
  moved: 'moved to another node',
  merged: 'its change merged',
  change_landed: 'its change landed',
  continued: 'continued',
  error: 'failed',
}

/** How one session of the work stands, in a few words. */
export function attemptState(a: { state: string; end_reason: string | null }): string {
  if (a.end_reason) return ENDED[a.end_reason] ?? a.end_reason.replaceAll('_', ' ')
  return a.state.replaceAll('_', ' ')
}

/** One entry of the links row: a link, or (no `href`) a value to read. */
export interface WorkLink {
  text: string
  href: string | null
  /** A dim word after it: a review's state, a request's state. */
  note?: string
  /** Shown on hover: what the short text stands for. */
  title?: string
  /** The raw id of the record the text names: on hover and to copy. */
  id?: string
  /** What the id names, so Copy takes its name rather than the chip's text. */
  kind?: 'task' | 'session'
  /** The page this row is on. */
  here?: boolean
  external?: boolean
}

/** A labelled run of links; a group without a label is its links alone. */
export interface WorkLinkGroup {
  label: string | null
  links: WorkLink[]
}

/**
 * Everything linked to a piece of work, in the order its links row shows it:
 * Task · Plan · Sessions · Review · pull or merge request · Branch. `here`
 * is the page the row is on, so it does not link that page to itself. On a
 * task's page the row is its plan and branch: the page lists its sessions and
 * reviews, with their outcomes, in sections of their own.
 */
export function workLinks(l: WorkLinks, here: { itemId?: string | null; sessionId?: string | null }): WorkLinkGroup[] {
  const groups: WorkLinkGroup[] = []
  if (l.task && here.itemId !== l.task.id) {
    groups.push({ label: null, links: [{ text: 'Task', href: `/tasks/${l.task.id}`, title: l.task.title || undefined, id: l.task.id, kind: 'task' }] })
  }
  if (l.plan) {
    const { session, slug } = l.plan
    groups.push({
      label: null,
      links: [
        session
          ? { text: 'Plan', href: `/sessions/${session}`, title: `written by ${nameOf('session', session)}`, here: session === here.sessionId }
          : { text: slug ?? 'Plan', href: null, title: 'the document an older release wrote the plan as' },
      ],
    })
  }
  if (l.sessions.length && !here.itemId) {
    groups.push({
      label: 'Sessions',
      links: l.sessions.map((s) => ({
        text: `${s.phase} ${nameOf('session', s.id)}`,
        href: `/sessions/${s.id}`,
        id: s.id,
        kind: 'session',
        title: attemptState(s),
        here: s.id === here.sessionId,
      })),
    })
  }
  const reviews = here.itemId ? [] : [...l.reviews].sort((a, b) => a.created_ms - b.created_ms)
  if (reviews.length) {
    groups.push({
      label: null,
      links: reviews.map((r) => ({ text: 'Review', href: `/reviews/${r.id}`, note: r.state.replaceAll('_', ' '), title: r.title })),
    })
  }
  const published = reviews.flatMap((r) =>
    r.url
      ? [{ text: requestName(r.url) ?? 'Pull request', href: r.url, note: r.forge_state ?? undefined, title: r.url, external: true }]
      : [],
  )
  if (published.length) groups.push({ label: null, links: published })
  if (l.branch) groups.push({ label: 'Branch', links: [{ text: l.branch, href: null }] })
  return groups
}

/** States and end reasons a session is continued from: it went wrong or was cut off. */
const CONTINUABLE_STATES = new Set(['failed', 'killed_budget', 'suspended'])
const CONTINUABLE_ENDS = new Set(['error', 'killed_user', 'budget', 'node_restart', 'provider_exhausted', 'harness_died'])

/**
 * The actions a session page adds beside the state, by state alone:
 * a plan session that wrote its plan offers Execute and End; one that failed,
 * was stopped, ran out of budget, was cut off by a restart or an exhausted
 * provider, or is suspended offers Continue and End; anything else, nothing.
 * Nothing once another session continues it, nor for a review session or an
 * external agent. A suspended session's End is its own stop control.
 */
export function sessionActions(
  s: { id: string; state: string; phase: string; end_reason: string | null; harness_id?: string },
  links: WorkLinks | null,
): { execute: boolean; continue: boolean; end: boolean } {
  const none = { execute: false, continue: false, end: false }
  if (s.phase === 'review' || s.phase === 'coordinator' || s.harness_id === 'external') return none
  if (links?.sessions.some((o) => o.continued_from === s.id)) return none
  if (links?.task && links.task.state === 'closed') return none
  if (s.phase === 'plan' && s.end_reason === 'phase_done' && links?.plan) return { execute: true, continue: false, end: true }
  if (CONTINUABLE_STATES.has(s.state) || (s.end_reason && CONTINUABLE_ENDS.has(s.end_reason))) {
    return { execute: false, continue: true, end: s.state !== 'suspended' }
  }
  return none
}

/**
 * The session a task's Execute carries on from: its latest, once it has
 * ended or is suspended and nothing continues it. Null starts a new one.
 */
export function executeFrom(links: WorkLinks | null): string | null {
  const latest = links?.sessions.at(-1)
  if (!latest || latest.phase === 'review') return null
  if (links!.sessions.some((o) => o.continued_from === latest.id)) return null
  const ended = latest.end_reason !== null || latest.state === 'suspended' || ['closed', 'failed', 'killed_budget'].includes(latest.state)
  return ended ? latest.id : null
}

/** A review's row on its task's page: approved landed, new waits on the
 *  operator's verdict, rejected, sent back or gone is put away, and the rest (claimed,
 *  revising, publishing) is under way. */
export function reviewTone(state: string): 'ok' | 'dim' | 'run' | 'wait' {
  switch (state) {
    case 'approved':
    case 'acknowledged':
      return 'ok'
    case 'new':
      return 'wait'
    case 'rejected':
    case 'changes_requested':
    case 'gone':
      return 'dim'
    default:
      return 'run'
  }
}
