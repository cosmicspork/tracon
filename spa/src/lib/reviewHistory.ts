// The review list (/reviews): every review this node holds or mirrors, in
// one of four views, newest first, a page at a time. A published row says
// what the forge says of its change now, from the node's follow snapshots.
// What the screen asks the node for and how it names and tones each row.

import { nameOf } from './names'
import type { ReviewHistoryRow, ReviewStanding } from './types'

export type HistoryView = 'needs_look' | 'open' | 'published' | 'all'

export const HISTORY_VIEWS: readonly { id: HistoryView; label: string }[] = [
  { id: 'needs_look', label: 'Needs a look' },
  { id: 'open', label: 'Open' },
  { id: 'published', label: 'Published' },
  { id: 'all', label: 'All' },
]

/** What the list is narrowed to. */
export interface HistoryFilter {
  view: HistoryView
  /** Only reviews from a harness the operator runs. */
  external: boolean
  /** One channel, or '' for all. */
  channel: string
  /** One forge project (`owner/name`), or '' for all. */
  repo: string
  /** Matched against the title, the branch and the change's number. */
  q: string
}

/** The query for one page: the first, or the one after `before` (a page's `next`). */
export function historyQuery(filter: HistoryFilter, before: string | null = null): string {
  const q = new URLSearchParams({ view: filter.view })
  if (filter.external) q.set('source', 'external')
  if (filter.channel) q.set('channel', filter.channel)
  if (filter.repo) q.set('repo', filter.repo)
  if (filter.q.trim()) q.set('q', filter.q.trim())
  if (before) q.set('before', before)
  return q.toString()
}

/** Where the work is: the forge project, else the provider. */
export function repoLabel(r: Pick<ReviewHistoryRow, 'project' | 'provider'>): string {
  return r.project || r.provider
}

/**
 * Where a review came from: the session that submitted it, by name, or a
 * harness the operator runs, by the lane it gave, on its channel.
 */
export function sourceLabel(r: ReviewHistoryRow): string {
  if (r.session_id) return nameOf('session', r.session_id)
  return ['your own harness', r.lane, r.channel].filter(Boolean).join(' · ')
}

/** Rows from a later page added after those already shown, each review once. */
export function appendPage(shown: ReviewHistoryRow[], page: ReviewHistoryRow[]): ReviewHistoryRow[] {
  const seen = new Set(shown.map((r) => r.id))
  return [...shown, ...page.filter((r) => !seen.has(r.id))]
}

const OPEN_STATES = ['new', 'claimed', 'revising', 'publishing']

/** Whether the review still waits on a verdict or on its publication. */
export function isOpen(r: ReviewHistoryRow): boolean {
  return OPEN_STATES.includes(r.state)
}

/** Whether something happened to its published change since it was last opened. */
export function needsLook(r: ReviewHistoryRow): boolean {
  return (r.standing?.needs_look.length ?? 0) > 0
}

/** The section an "all" row sits under, in the order they are shown. */
export type HistorySection = 'after' | 'open' | 'published' | 'unpublished'

export const SECTION_INFO: Record<HistorySection, { heading: string; hint: string }> = {
  after: { heading: 'after publication', hint: 'published, and something happened since you last opened it' },
  open: { heading: 'open', hint: 'waiting on a verdict or on publishing; Home has them first' },
  published: { heading: 'published', hint: 'newest first' },
  unpublished: { heading: 'not published', hint: 'rejected' },
}

export function sectionOf(r: ReviewHistoryRow): HistorySection {
  if (needsLook(r)) return 'after'
  if (isOpen(r)) return 'open'
  if (r.state === 'approved') return 'published'
  return 'unpublished'
}

/** `rows` grouped by section, in section order, each keeping the list's order; empty sections left out. */
export function sections(rows: ReviewHistoryRow[]): { section: HistorySection; rows: ReviewHistoryRow[] }[] {
  const order: HistorySection[] = ['after', 'open', 'published', 'unpublished']
  return order
    .map((section) => ({ section, rows: rows.filter((r) => sectionOf(r) === section) }))
    .filter((s) => s.rows.length > 0)
}

export type HistoryTone = 'crit' | 'wait' | 'run' | 'ok' | 'dim'

/** The gutter's tone: a failure is crit, what wants reading is wait, an open change runs, a merge is ok. */
export function rowTone(r: ReviewHistoryRow): HistoryTone {
  const st = r.standing
  if (st?.needs_look.some((why) => why === 'ci_failed' || why === 'base_ci_failed')) return 'crit'
  if (st && st.needs_look.length) return 'wait'
  if (isOpen(r)) return 'wait'
  if (r.state === 'rejected') return 'dim'
  if (!st) return 'ok'
  if (st.state === 'merged') return st.ci === 'failed' ? 'crit' : 'ok'
  if (st.state === 'closed') return 'dim'
  return 'run'
}

/** The row's lead word, before its title. */
export function rowLabel(r: ReviewHistoryRow): string {
  const st = r.standing
  if (st && st.needs_look.length) return lookLabel(st, r)
  switch (r.state) {
    case 'new':
      return 'Waiting on you'
    case 'claimed':
      return 'Being read'
    case 'revising':
      return 'Revising'
    case 'publishing':
      return 'Publishing'
    case 'rejected':
      return 'Rejected'
  }
  if (!st) return 'Published'
  if (st.state === 'merged') return st.ci === 'failed' ? `Merged, then ${r.base || 'the base'} failed` : 'Merged'
  if (st.state === 'closed') return 'Closed unmerged'
  return st.draft ? 'Draft' : 'Open'
}

function lookLabel(st: ReviewStanding, r: ReviewHistoryRow): string {
  const why = st.needs_look[0]
  if (why === 'base_ci_failed') return `Merged, then ${r.base || 'the base'} failed`
  if (why === 'ci_failed') return 'CI failed'
  if (why === 'comments') return st.unread === 1 ? '1 new comment' : `${st.unread} new comments`
  return `Conflicts with ${r.base || 'its base'}`
}

/** The CI chip: where it ran and how it went, or null when nothing ran. */
export function ciChip(st: ReviewStanding | null | undefined, base: string | null = null): { label: string; tone: 'ok' | 'crit' | 'wait' } | null {
  if (!st?.ci) return null
  const where = st.ci_on === 'base' ? `CI on ${base || 'the base'}` : 'CI'
  const tone = st.ci === 'failed' ? 'crit' : st.ci === 'pending' ? 'wait' : 'ok'
  const word = st.ci === 'failed' ? 'failed' : st.ci === 'pending' ? 'running' : 'passed'
  return { label: `${where} ${word}`, tone }
}

/** Repositories to offer as a filter: those seen so far, and the one chosen. */
export function repoChoices(seen: Iterable<string>, chosen: string): string[] {
  const out = new Set([...seen].filter(Boolean))
  if (chosen) out.add(chosen)
  return [...out].sort()
}
