// What a session is linked to, and the few actions its page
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
  kind?: 'session'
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
 * Plan · Sessions · Review · pull or merge request · Branch. `here`
 * is the page the row is on, so it does not link that page to itself.
 */
export function workLinks(l: WorkLinks, here: { sessionId?: string | null }): WorkLinkGroup[] {
  const groups: WorkLinkGroup[] = []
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
  if (l.sessions.length) {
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
  const reviews = [...l.reviews].sort((a, b) => a.created_ms - b.created_ms)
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
  if (s.phase === 'plan' && s.end_reason === 'phase_done' && links?.plan) return { execute: true, continue: false, end: true }
  if (CONTINUABLE_STATES.has(s.state) || (s.end_reason && CONTINUABLE_ENDS.has(s.end_reason))) {
    return { execute: false, continue: true, end: s.state !== 'suspended' }
  }
  return none
}
