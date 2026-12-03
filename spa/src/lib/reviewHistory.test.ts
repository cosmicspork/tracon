import { expect, test } from 'bun:test'
import {
  appendPage,
  ciChip,
  historyQuery,
  repoChoices,
  repoLabel,
  rowLabel,
  rowTone,
  sections,
  sourceLabel,
  type HistoryFilter,
} from './reviewHistory'
import type { ReviewHistoryRow, ReviewStanding } from './types'

function row(o: Partial<ReviewHistoryRow> = {}): ReviewHistoryRow {
  return {
    id: 'r1',
    node_id: 'n1',
    held_here: true,
    channel: 'personal',
    session_id: null,
    lane: 'laptop',
    title: 'Clamp the refill',
    provider: 'github',
    project: 'o/orbit',
    base: null,
    branch: 'feat/x',
    state: 'approved',
    publish_result: null,
    decided_ms: 1,
    created_ms: 1,
    at_ms: 1,
    standing: null,
    ...o,
  }
}

function standing(o: Partial<ReviewStanding> = {}): ReviewStanding {
  return {
    state: 'open',
    draft: false,
    ci: 'passed',
    ci_on: 'head',
    conflicts: false,
    unread: 0,
    follow_ups: 0,
    looked_ms: 1,
    needs_look: [],
    ...o,
  }
}

const all: HistoryFilter = { view: 'all', external: false, channel: '', repo: '', q: '' }

test('the query names the view, narrowed as filtered, after a page', () => {
  expect(historyQuery(all)).toBe('view=all')
  expect(historyQuery({ view: 'needs_look', external: true, channel: 'work', repo: 'o/r', q: ' #12 ' }, '50:r9')).toBe(
    'view=needs_look&source=external&channel=work&repo=o%2Fr&q=%2312&before=50%3Ar9',
  )
})

test('a row names its repository and source', () => {
  expect(repoLabel(row())).toBe('o/orbit')
  expect(repoLabel(row({ project: null }))).toBe('github')
  expect(sourceLabel(row())).toBe('your own harness · laptop · personal')
  expect(sourceLabel(row({ lane: null }))).toBe('your own harness · personal')
  expect(sourceLabel(row({ session_id: '0190c8a2-0000-7000-8000-000000000001' }))).toStartWith('session-')
})

test('a row leads with why it needs a look, else where the change stands', () => {
  expect(rowLabel(row({ state: 'new', decided_ms: null }))).toBe('Waiting on you')
  expect(rowLabel(row({ state: 'rejected' }))).toBe('Rejected')
  expect(rowLabel(row())).toBe('Published')
  expect(rowLabel(row({ standing: standing({ draft: true }) }))).toBe('Draft')
  expect(rowLabel(row({ standing: standing({ state: 'merged' }) }))).toBe('Merged')
  expect(rowLabel(row({ standing: standing({ state: 'closed' }) }))).toBe('Closed unmerged')
  expect(rowLabel(row({ standing: standing({ needs_look: ['ci_failed'] }) }))).toBe('CI failed')
  expect(rowLabel(row({ standing: standing({ needs_look: ['comments'], unread: 2 }) }))).toBe('2 new comments')
  expect(rowLabel(row({ base: 'main', standing: standing({ needs_look: ['conflicts'] }) }))).toBe('Conflicts with main')
  expect(
    rowLabel(row({ base: 'main', standing: standing({ state: 'merged', ci: 'failed', ci_on: 'base', needs_look: ['base_ci_failed'] }) })),
  ).toBe('Merged, then main failed')
})

test('a failure is crit, what wants reading waits, an open change runs, a merge is ok', () => {
  expect(rowTone(row({ standing: standing({ needs_look: ['ci_failed'] }) }))).toBe('crit')
  expect(rowTone(row({ standing: standing({ needs_look: ['comments'] }) }))).toBe('wait')
  expect(rowTone(row({ state: 'claimed' }))).toBe('wait')
  expect(rowTone(row({ standing: standing() }))).toBe('run')
  expect(rowTone(row({ standing: standing({ state: 'merged' }) }))).toBe('ok')
  expect(rowTone(row({ standing: standing({ state: 'merged', ci: 'failed', ci_on: 'base' }) }))).toBe('crit')
  expect(rowTone(row({ standing: standing({ state: 'closed' }) }))).toBe('dim')
  expect(rowTone(row({ state: 'rejected' }))).toBe('dim')
})

test('CI says where it ran', () => {
  expect(ciChip(standing())).toEqual({ label: 'CI passed', tone: 'ok' })
  expect(ciChip(standing({ ci: 'failed', ci_on: 'base' }), 'main')).toEqual({ label: 'CI on main failed', tone: 'crit' })
  expect(ciChip(standing({ ci: 'pending' }))).toEqual({ label: 'CI running', tone: 'wait' })
  expect(ciChip(standing({ ci: null }))).toBeNull()
  expect(ciChip(null)).toBeNull()
})

test('all is grouped: after publication first, then open, published, not published', () => {
  const rows = [
    row({ id: 'p', standing: standing() }),
    row({ id: 'x', state: 'rejected' }),
    row({ id: 'o', state: 'new' }),
    row({ id: 'l', standing: standing({ needs_look: ['comments'] }) }),
  ]
  expect(sections(rows).map((s) => [s.section, s.rows.map((r) => r.id)])).toEqual([
    ['after', ['l']],
    ['open', ['o']],
    ['published', ['p']],
    ['unpublished', ['x']],
  ])
})

test('the repository filter offers what was seen and keeps the choice', () => {
  expect(repoChoices(['b/r', 'a/r', ''], 'c/r')).toEqual(['a/r', 'b/r', 'c/r'])
})

test('a later page adds only reviews not shown yet', () => {
  const shown = [row({ id: 'a' }), row({ id: 'b' })]
  expect(appendPage(shown, [row({ id: 'b' }), row({ id: 'c' })]).map((r) => r.id)).toEqual(['a', 'b', 'c'])
})
