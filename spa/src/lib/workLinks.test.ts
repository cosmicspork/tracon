import { expect, test } from 'bun:test'
import { generatedName } from './names'
import { attemptState, executeFrom, reviewTone, sessionActions, workLinks } from './workLinks'
import type { WorkLinks } from './types'

const links = (over: Partial<WorkLinks> = {}): WorkLinks => ({
  channel: 'personal',
  task: { id: 'tttttttt-1', title: 'Fix the invoices', state: 'open' },
  plan: { session: 'aaaaaaaa-1', hash: 'h' },
  sessions: [
    { id: 'aaaaaaaa-1', phase: 'plan', state: 'closed', end_reason: 'phase_done', continued_from: null, created_ms: 1 },
    { id: 'bbbbbbbb-2', phase: 'execute', state: 'failed', end_reason: 'error', continued_from: 'aaaaaaaa-1', created_ms: 2 },
  ],
  reviews: [
    {
      id: 'rrrrrrrr-1',
      title: 'Fix the invoices',
      state: 'approved',
      session_id: 'bbbbbbbb-2',
      created_ms: 1,
      url: 'https://github.test/o/r/pull/149',
      forge_state: 'open',
    },
  ],
  branch: 'fix/invoices',
  ...over,
})

test('a session says how it ended', () => {
  expect(attemptState({ state: 'closed', end_reason: 'node_restart' })).toBe('node restarted')
  expect(attemptState({ state: 'failed', end_reason: 'error' })).toBe('failed')
  expect(attemptState({ state: 'closed', end_reason: 'something_new' })).toBe('something new')
  expect(attemptState({ state: 'waiting_on_you', end_reason: null })).toBe('waiting on you')
})

test('the links row names everything linked to the work, in order', () => {
  const groups = workLinks(links(), { sessionId: 'bbbbbbbb-2' })
  const texts = groups.flatMap((g) => g.links.map((l) => l.text))
  expect(texts).toEqual([
    'Task',
    'Plan',
    `plan ${generatedName('session', 'aaaaaaaa-1')}`,
    `execute ${generatedName('session', 'bbbbbbbb-2')}`,
    'Review',
    'PR #149',
    'fix/invoices',
  ])
  const here = groups.flatMap((g) => g.links).find((l) => l.here)
  expect(here?.id).toBe('bbbbbbbb-2')
  // A chip's text is not a handle ("Task", "execute <name>"); its kind lets Copy take the record's name.
  expect(groups.flatMap((g) => g.links).filter((l) => l.kind).map((l) => [l.kind, l.id])).toEqual([
    ['task', 'tttttttt-1'],
    ['session', 'aaaaaaaa-1'],
    ['session', 'bbbbbbbb-2'],
  ])
  const pr = groups.flatMap((g) => g.links).find((l) => l.text === 'PR #149')
  expect(pr).toMatchObject({ href: 'https://github.test/o/r/pull/149', note: 'open', external: true })
})

test('the links row leaves out what the work does not have', () => {
  const groups = workLinks(links({ plan: null, reviews: [], branch: null }), { sessionId: 'bbbbbbbb-2' })
  expect(groups.flatMap((g) => g.links.map((l) => l.text))).toEqual([
    'Task',
    `plan ${generatedName('session', 'aaaaaaaa-1')}`,
    `execute ${generatedName('session', 'bbbbbbbb-2')}`,
  ])
})

test("on a task's page the row is its plan and branch: the page lists sessions and reviews itself", () => {
  const groups = workLinks(links(), { itemId: 'tttttttt-1' })
  expect(groups.flatMap((g) => g.links.map((l) => l.text))).toEqual(['Plan', 'fix/invoices'])
})

test('a session page offers its actions by state alone', () => {
  const l = links({ sessions: [links().sessions[0]] })
  const plan = { id: 'aaaaaaaa-1', state: 'closed', phase: 'plan', end_reason: 'phase_done' }
  expect(sessionActions(plan, l)).toEqual({ execute: true, continue: false, end: true })
  expect(sessionActions(plan, links({ plan: null, sessions: [links().sessions[0]] }))).toEqual({ execute: false, continue: false, end: false })
  const failed = { id: 'bbbbbbbb-2', state: 'failed', phase: 'execute', end_reason: 'error' }
  expect(sessionActions(failed, links())).toEqual({ execute: false, continue: true, end: true })
  for (const end_reason of ['killed_user', 'budget', 'node_restart', 'provider_exhausted']) {
    expect(sessionActions({ ...failed, state: 'closed', end_reason }, links()).continue).toBe(true)
  }
  // Suspended: its own stop control is the End.
  expect(sessionActions({ ...failed, state: 'suspended', end_reason: null }, links())).toEqual({ execute: false, continue: true, end: false })
  // Ended with its work done, live, continued already, or its task closed: nothing.
  expect(sessionActions({ ...failed, state: 'closed', end_reason: 'item_close' }, links()).continue).toBe(false)
  expect(sessionActions({ ...failed, state: 'running', end_reason: null }, links()).continue).toBe(false)
  expect(sessionActions(plan, links()).execute).toBe(false)
  expect(sessionActions(failed, links({ task: { id: 't', title: 't', state: 'closed' } })).continue).toBe(false)
})

test("a task's Execute carries on from its latest session once it has ended", () => {
  expect(executeFrom(links())).toBe('bbbbbbbb-2')
  expect(executeFrom(links({ sessions: [] }))).toBe(null)
  const live = { id: 'cccccccc-3', phase: 'execute', state: 'running', end_reason: null, continued_from: null, created_ms: 3 }
  expect(executeFrom(links({ sessions: [live] }))).toBe(null)
  expect(executeFrom(null)).toBe(null)
})

test("a review's row on its task's page", () => {
  expect(reviewTone('approved')).toBe('ok')
  expect(reviewTone('new')).toBe('wait')
  expect(reviewTone('rejected')).toBe('dim')
  expect(reviewTone('revising')).toBe('run')
})

test('the plan links to the session that wrote it, and one an older release wrote as a document is its slug', () => {
  const of = (plan: WorkLinks['plan']) => workLinks(links({ plan }), { sessionId: 'bbbbbbbb-2' }).flatMap((g) => g.links)
  expect(of({ session: 'aaaaaaaa-1', hash: 'h' }).find((l) => l.text === 'Plan')?.href).toBe('/sessions/aaaaaaaa-1')
  expect(of({ session: null, slug: 'plan-tttttttt', hash: 'h' }).find((l) => l.text === 'plan-tttttttt')?.href).toBeNull()
})
