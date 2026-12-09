import { expect, test } from 'bun:test'
import { generatedName } from './names'
import { acceptOffer, attemptState, carries, closeOffer, nextLook, reviewTone, verbs, workLinks } from './continuation'
import type { Continuation, ContinuationAttempt } from './types'

const attempt = (over: Partial<ContinuationAttempt>): ContinuationAttempt => ({
  id: 'aaaaaaaa-1',
  phase: 'execute',
  model: 'm/a',
  harness: 'claude',
  state: 'closed',
  end_reason: null,
  last_error: null,
  tokens_used: 0,
  created_ms: 1,
  continued_from: null,
  parent_session: null,
  archived: false,
  ...over,
})

test('an attempt says how it ended, and why when it failed', () => {
  expect(attemptState(attempt({ end_reason: 'node_restart' }))).toBe('node restarted')
  expect(attemptState(attempt({ end_reason: 'error', last_error: 'tests red' }))).toBe('failed: tests red')
  expect(attemptState(attempt({ end_reason: 'harness_died', last_error: 'killed by SIGKILL (exit 137)' }))).toBe(
    'harness died: killed by SIGKILL (exit 137)',
  )
  expect(attemptState(attempt({ end_reason: 'something_new' }))).toBe('something new')
  expect(attemptState(attempt({ state: 'waiting_on_you' }))).toBe('waiting on you')
})

test('lineage points only at attempts in the same work', () => {
  const a = attempt({ id: 'aaaaaaaa-1' })
  const b = attempt({ id: 'bbbbbbbb-2', continued_from: 'aaaaaaaa-1' })
  const stray = attempt({ id: 'cccccccc-3', parent_session: 'elsewhere' })
  expect(carries(a, [a, b])).toBe(null)
  expect(carries(b, [a, b])).toBe(generatedName('session', 'aaaaaaaa-1'))
  expect(carries(stray, [a, stray])).toBe(null)
})

test('the verbs follow what the node allows', () => {
  const base = {
    next: { kind: 'continue', text: '', session_id: 'b' },
    actions: { continue_from: 'b', abandon: true },
  } as unknown as Continuation
  expect(verbs(base)).toEqual({ continue: true, changeApproach: true, abandon: true })
  expect(verbs({ ...base, next: { ...base.next, kind: 'change_approach' } })).toEqual({
    continue: false,
    changeApproach: true,
    abandon: true,
  })
  expect(verbs({ ...base, actions: { continue_from: null, abandon: false, close: false } })).toEqual({
    continue: false,
    changeApproach: false,
    abandon: false,
  })
})

const item = (over: Partial<Continuation> = {}): Continuation => ({
  kind: 'item',
  id: 'wi-2',
  channel: 'personal',
  intent: { title: 'Rate-limit the export', body: '', source: 'item' },
  attempts: [attempt({ id: 'aaaaaaaa-1', phase: 'plan', end_reason: 'phase_done' }), attempt({ id: 'bbbbbbbb-2' })],
  blockers: [],
  next: { kind: 'done', text: '', session_id: null },
  workspace: { id: 'bbbbbbbb-2', branch: 'feat/rate-limits', session_id: 'bbbbbbbb-2' },
  decisions: { plan: 'plan-wi-2', answered: [] },
  evidence: {
    reviews: [
      {
        id: 'rev-7',
        session_id: 'bbbbbbbb-2',
        title: 'feat: rate limits',
        state: 'published',
        verdict_reason: null,
        publish_result: 'https://github.com/o/r/pull/149',
        forge_state: 'merged',
        head_sha: 'abc',
        created_ms: 5,
      },
    ],
    shown: [],
  },
  actions: { continue_from: null, abandon: false, close: false },
  follow: null,
  ...over,
})

const read = (groups: ReturnType<typeof workLinks>) =>
  groups.map((g) => [g.label, ...g.links.map((l) => [l.text, l.note ?? '', l.href ?? ''].filter(Boolean).join(' '))].filter(Boolean).join(': '))

test('the links bar names everything linked to the work, in order', () => {
  expect(read(workLinks(item(), { sessionId: 'bbbbbbbb-2' }))).toEqual([
    'Task /tasks/wi-2',
    'Plan doc /docs/personal/plan-wi-2',
    `Sessions: plan ${generatedName('session', 'aaaaaaaa-1')} /sessions/aaaaaaaa-1: execute ${generatedName('session', 'bbbbbbbb-2')} /sessions/bbbbbbbb-2`,
    'Review published /reviews/rev-7',
    'PR #149 merged https://github.com/o/r/pull/149',
    'Branch: feat/rate-limits',
  ])
  const here = workLinks(item(), { sessionId: 'bbbbbbbb-2' }).find((g) => g.label === 'Sessions')!.links
  expect(here.map((l) => l.here)).toEqual([false, true])
})

test('the links bar leaves out what the work does not have, and the task on its own page', () => {
  const bare = item({
    attempts: [],
    workspace: null,
    decisions: { plan: null, answered: [] },
    evidence: { reviews: [], shown: [] },
  })
  expect(read(workLinks(bare, { itemId: 'wi-2' }))).toEqual([])
  // A review not yet published, or published without an address, has no PR.
  const pushed = item({ evidence: { reviews: [{ ...item().evidence.reviews[0], state: 'approved', publish_result: 'pushed abc' }], shown: [] } })
  expect(read(workLinks(pushed, { itemId: 'wi-2' }))).toEqual([
    'Plan doc /docs/personal/plan-wi-2',
    `Sessions: plan ${generatedName('session', 'aaaaaaaa-1')} /sessions/aaaaaaaa-1: execute ${generatedName('session', 'bbbbbbbb-2')} /sessions/bbbbbbbb-2`,
    'Review approved /reviews/rev-7',
    'Branch: feat/rate-limits',
  ])
})

test('closing the task is offered while it is open, prominently once its request is merged', () => {
  const base = {
    next: { kind: 'merge', text: 'PR #149 is open · merge it', session_id: 's' },
    actions: { continue_from: 's', abandon: true, close: true },
    follow: { url: 'u', label: 'PR #149', state: 'open', failed: [], new_comments: 0, changes_requested: false },
  } as unknown as Continuation
  expect(closeOffer(base)).toEqual({ prominent: false, text: null })
  expect(closeOffer({ ...base, follow: { ...base.follow!, state: 'merged' } })).toEqual({
    prominent: true,
    text: 'PR #149 merged',
  })
  expect(closeOffer({ ...base, follow: null })).toEqual({ prominent: false, text: null })
  expect(closeOffer({ ...base, actions: { ...base.actions, close: false } })).toBe(null)
})

test('accepting is offered for the candidate shown, prominently once its change merged', () => {
  const base = {
    next: { kind: 'merge', text: 'PR #149 is open · merge it', session_id: 's' },
    actions: { continue_from: 's', abandon: true, close: true, accept: 'c1' },
    follow: { url: 'u', label: 'PR #149', state: 'open', failed: [], new_comments: 0, changes_requested: false },
  } as unknown as Continuation
  expect(acceptOffer(base)).toEqual({ candidate: 'c1', prominent: false, text: 'Accepting closes the task once its change merges' })
  expect(
    acceptOffer({
      ...base,
      next: { kind: 'accept', text: 'PR #149 merged · accept it to close the task', session_id: 's' },
      follow: { ...base.follow!, state: 'merged' },
    }),
  ).toEqual({ candidate: 'c1', prominent: true, text: 'PR #149 merged · accept it to close the task' })
  // A task that ends at merge, or one already accepted, has nothing to accept; nor does an older node.
  expect(acceptOffer({ ...base, actions: { ...base.actions, accept: null } })).toBe(null)
  expect(acceptOffer({ ...base, actions: { continue_from: 's', abandon: true, close: true } })).toBe(null)
})

test('the next step is amber only when it waits on the operator', () => {
  expect(nextLook('answer').tone).toBe('')
  expect(nextLook('accept').tone).toBe('')
  expect(nextLook('change_approach').tone).toBe('crit')
  expect(nextLook('unblock').tone).toBe('dim')
  expect(nextLook('done').tone).toBe('ok')
  expect(nextLook('execute').tone).toBe('info')
  expect(nextLook('watch').tone).toBe('info')
})

test("a review's row on its task's page", () => {
  expect(reviewTone('approved')).toBe('ok')
  expect(reviewTone('new')).toBe('wait')
  expect(reviewTone('changes_requested')).toBe('dim')
  expect(reviewTone('revising')).toBe('run')
})
