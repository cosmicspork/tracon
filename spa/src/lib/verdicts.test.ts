import { describe, expect, test } from 'bun:test'
import type { ReviewerView } from './types'
import { readFileSync } from 'node:fs'
import {
  basisLabel,
  checksState,
  composeGeneratedDetails,
  composerLabel,
  openerFor,
  draftControl,
  publishedChange,
  requestName,
  publishedLabel,
  rereadDelay,
  lostOwner,
  ownersReviewer,
  rereadPeer,
  WATCH_RENEW_MS,
  rereadReviewer,
  reviewerControl,
  startedHow,
  unavailable,
  unreachableReviewer,
} from './verdicts'

const ready = { busy: false, publishing: false, stale: [] as string[], reason: '' }

describe('verdict availability', () => {
  test('approve needs nothing but a current, settled review', () => {
    expect(unavailable('approve', ready)).toBeNull()
    expect(unavailable('approve', { ...ready, stale: ['a.txt'] })).toContain('a.txt changed since submit')
    expect(unavailable('approve', { ...ready, stale: ['a', 'b'] })).toContain('2 files')
    expect(unavailable('approve', { ...ready, publishing: true })).toContain('reconcile')
  })

  test('approve says why when this node cannot publish it', () => {
    expect(unavailable('approve', { ...ready, readiness: { ready: true } })).toBeNull()
    const problem = 'no GitHub token (GITHUB_TOKEN) is stored on this node'
    expect(unavailable('approve', { ...ready, readiness: { ready: false, problem } })).toBe(
      `cannot publish from this node yet: ${problem}`,
    )
    expect(unavailable('approve', { ...ready, readiness: { ready: false } })).toContain('cannot publish')
    // Sending it back needs no token.
    expect(unavailable('revise', { ...ready, reason: 'x', readiness: { ready: false } })).toBeNull()
    // A stale review is named first: binding a token would not make it approvable.
    expect(unavailable('approve', { ...ready, stale: ['a'], readiness: { ready: false } })).toContain('changed since submit')
  })

  test('approve under generated details waits for an opener', () => {
    const blank = { required: true, text: ' \n ' }
    expect(unavailable('approve', { ...ready, opener: blank })).toBe('write an opener above the generated details')
    expect(unavailable('approve', { ...ready, opener: { ...blank, where: 'the desktop' } })).toBe(
      'write the opener on the desktop',
    )
    expect(unavailable('approve', { ...ready, opener: { ...blank, where: 'atlas' } })).toBe('write the opener on atlas')
    expect(unavailable('approve', { ...ready, opener: { required: true, text: 'Fixes it.' } })).toBeNull()
    expect(unavailable('approve', { ...ready, opener: { required: false, text: '' } })).toBeNull()
    expect(unavailable('approve', { ...ready, opener: null })).toBeNull()
    // Sending it back needs none.
    expect(unavailable('revise', { ...ready, reason: 'x', opener: blank })).toBeNull()
    // A stale review is named first: an opener would not make it approvable.
    expect(unavailable('approve', { ...ready, stale: ['a'], opener: blank })).toContain('changed since submit')
  })

  test('the opener goes above whichever description approval sends', () => {
    const at = (on: boolean, change: boolean, describe: boolean, initial = false) =>
      openerFor(on, { change, describe, initial })
    expect(at(true, false, false)).toBe('body')
    expect(at(true, false, true)).toBe('description')
    expect(at(true, true, true)).toBe('description')
    // Push-only: the change's text is left as it is.
    expect(at(true, true, false)).toBeNull()
    // A repository's first push opens no change.
    expect(at(true, false, false, true)).toBeNull()
    expect(at(false, false, false)).toBeNull()
    expect(at(false, true, true)).toBeNull()
  })

  test('what the forge gets folds the agent text beneath the opener', () => {
    expect(composeGeneratedDetails('  Fixes the flaky sync.\n', '\n## What\n\nLong text.\n')).toBe(
      'Fixes the flaky sync.\n\n<details>\n<summary>Generated details</summary>\n\n## What\n\nLong text.\n\n</details>',
    )
    expect(composeGeneratedDetails('Fixes the flaky sync.', ' \n')).toBe('Fixes the flaky sync.')
    expect(composeGeneratedDetails(' ', 'text')).toBeNull()
  })

  test('the description is composed as the node composes it', () => {
    // The node's own tests check these same cases against what it publishes.
    const fixture = JSON.parse(readFileSync(new URL('../../fixtures/generated-details.json', import.meta.url), 'utf8')) as {
      cases: { opener: string; body: string; published: string | null }[]
    }
    for (const c of fixture.cases) {
      expect(composeGeneratedDetails(c.opener, c.body)).toBe(c.published)
    }
  })

  test('a verdict that sends a reason says it needs one', () => {
    expect(unavailable('revise', ready)).toBe('say what should change, or open a thread')
    expect(unavailable('reject', { ...ready, reason: '   ' })).toBe('say why you are rejecting it')
    // Unresolved threads say what to change on their own; a rejection still needs its reason.
    expect(unavailable('revise', { ...ready, openThreads: 2 })).toBeNull()
    expect(unavailable('reject', { ...ready, openThreads: 2 })).toBe('say why you are rejecting it')
    expect(unavailable('revise', { ...ready, reason: 'rename it' })).toBeNull()
    // A stale review can still be sent back: that is how it gets resubmitted.
    expect(unavailable('revise', { ...ready, reason: 'x', stale: ['a'] })).toBeNull()
  })

  test('the composer is labelled for what it sends', () => {
    expect(composerLabel('reject', 0)).toContain('rejecting')
    expect(composerLabel('revise', 2)).toContain('2 files')
    expect(composerLabel('revise', 0)).toBe('What should change? The agent reads this.')
  })

  test('the published change is read from the forge URL', () => {
    expect(publishedChange('https://github.com/o/r/pull/418')).toEqual({ url: 'https://github.com/o/r/pull/418', number: 418 })
    expect(publishedChange('https://gitlab.example/g/p/-/merge_requests/7#note_1')?.number).toBe(7)
    expect(publishedChange('https://forge.example/o/r/compare/main...x')).toEqual({ url: 'https://forge.example/o/r/compare/main...x', number: null })
    expect(publishedChange('pushed abc123')).toBeNull()
    expect(publishedChange(null)).toBeNull()
    expect(publishedChange('')).toBeNull()
  })

  test('a published request is named by its number, not by its address', () => {
    expect(requestName('https://github.com/o/r/pull/149')).toBe('PR #149')
    expect(requestName('https://gitlab.example/g/p/-/merge_requests/7')).toBe('MR !7')
    expect(requestName('https://forge.example/o/r/compare/main...x')).toBeNull()
    expect(requestName(null)).toBeNull()
  })
})

describe('the published change in the review header', () => {
  test('names the change, and where it stands once the forge was read', () => {
    expect(publishedLabel('github', { number: 149 }, null)).toBe('PR #149')
    expect(publishedLabel('github', { number: 149 }, { state: 'merged', draft: false })).toBe('PR #149 · merged')
    expect(publishedLabel('github', { number: 149 }, { state: 'open', draft: true })).toBe('PR #149 · open · draft')
    expect(publishedLabel('gitlab', { number: 7 }, { state: 'closed', draft: false })).toBe('MR !7 · closed')
    expect(publishedLabel('gitlab', { number: null }, undefined)).toBe('MR')
    expect(publishedLabel('github', { number: 9 }, { state: 'open', draft: false, conflicts: true })).toBe(
      'PR #9 · open · conflicts with its base',
    )
    const until = new Date(2026, 11, 3, 14, 5).getTime()
    const paused = publishedLabel('github', { number: 9 }, { state: 'open', draft: false, paused_until_ms: until })
    expect(paused).toStartWith("PR #9 · open · following paused by the forge's rate limit until ")
    expect(paused).toContain('05')
    expect(publishedLabel('github', { number: 9 }, { state: 'merged', draft: false, conflicts: true, paused_until_ms: until })).toBe(
      'PR #9 · merged',
    )
  })
})

describe('the draft state of a review\'s change', () => {
  const change = {
    number: 153,
    url: 'https://github.test/pull/153',
    state: 'open' as const,
    draft: true as boolean | null,
    why: 'revision 2 is checking' as string | null,
    by: 'node' as string | null,
    in_flight: null as { revision: number; started_ms: number } | null,
  }
  test('a draft says what it waits on and offers Mark ready', () => {
    expect(draftControl(change, false)).toEqual({
      note: 'draft: revision 2 is checking',
      actions: [{ label: 'Mark ready', ready: true }],
    })
    expect(draftControl({ ...change, why: null }, true)?.note).toBe('draft · the agent is mid-turn')
  })
  test('a ready change offers Back to draft, and says a revision is checking', () => {
    const ready = { ...change, draft: false, why: null, in_flight: { revision: 2, started_ms: 1 } }
    expect(draftControl(ready, false)).toEqual({
      note: 'revision 2 is checking',
      actions: [{ label: 'Back to draft', ready: false }],
    })
  })
  test('unknown offers both, and a merged or missing change offers nothing', () => {
    expect(draftControl({ ...change, draft: null, why: null }, false)?.actions.map((a) => a.label)).toEqual([
      'Mark ready',
      'Back to draft',
    ])
    expect(draftControl({ ...change, state: 'merged' }, false)).toBeNull()
    expect(draftControl(null, true)).toBeNull()
  })
})

const view = (over: Partial<ReviewerView> = {}): ReviewerView => ({
  state: 'none',
  model: 'm/reviewer',
  trigger: 'manual',
  source: 'session',
  bound: true,
  reason: null,
  revision: 1,
  ...over,
})

describe('the reviewer control', () => {
  test('with no review model there is nothing to start', () => {
    expect(reviewerControl('new', view({ bound: false, model: null }))).toEqual({ kind: 'no_model' })
  })

  test('a manual review never run on this revision offers to start one', () => {
    const reason = 'manual review: start a reviewer from the review page'
    expect(reviewerControl('new', view({ reason }))).toEqual({ kind: 'start', note: reason })
  })

  test('one starting or reading it offers nothing, and says since when', () => {
    expect(reviewerControl('new', view({ state: 'running', started_ms: 5 }))).toEqual({ kind: 'running', since: 5 })
    expect(reviewerControl('new', view({ state: 'starting' }))).toEqual({ kind: 'running', since: null })
    // The node is starting one it has not recorded yet.
    expect(reviewerControl('revising', view(), true)).toEqual({ kind: 'running', since: null })
  })

  test('a verdict on this revision offers to review again', () => {
    expect(reviewerControl('claimed', view({ state: 'done', verdict_revision: 1 }))).toEqual({ kind: 'again' })
  })

  test('a reviewer that failed or ran out of budget says why and offers a retry', () => {
    const reason = 'the reviewer used its token budget before giving a verdict'
    expect(reviewerControl('new', view({ state: 'failed', reason }))).toEqual({ kind: 'retry', reason })
    expect(reviewerControl('new', view({ state: 'failed' })).kind).toBe('retry')
  })

  test('a verdict on an earlier revision offers to review this one', () => {
    expect(reviewerControl('new', view({ revision: 2, verdict_revision: 1 }))).toEqual({ kind: 'stale', revision: 1 })
  })

  test('a decided or mirrored review offers nothing', () => {
    expect(reviewerControl('approved', view())).toEqual({ kind: 'hidden' })
    expect(reviewerControl('publishing', view())).toEqual({ kind: 'hidden' })
    expect(reviewerControl('new', null)).toEqual({ kind: 'hidden' })
  })

  test('a review read from the peer that owns it offers what the owner holds', () => {
    const owners = view({ state: 'failed', reason: 'out of budget' })
    const reviewer = ownersReviewer('peer', { state: 'fetched' }, owners)
    expect(reviewerControl('new', reviewer)).toEqual({ kind: 'retry', reason: 'out of budget' })
    expect(ownersReviewer(null, null, owners)).toBe(owners)
  })

  test('a peer review not read from its owner offers nothing, and says why', () => {
    for (const detail of [{ state: 'unreachable' as const, reason: 'gone' }, { state: 'moved' as const }, null]) {
      expect(reviewerControl('new', ownersReviewer('peer', detail, view()))).toEqual({ kind: 'hidden' })
    }
    for (const detail of [{ state: 'unreachable' as const, reason: 'gone' }, null]) {
      expect(unreachableReviewer('new', 'peer', detail, 'homelab')).toBe(
        "Reviewer runs on homelab; it can't be reached from here right now",
      )
    }
    // The owner answered, but this node has not mirrored its latest revision yet.
    expect(unreachableReviewer('new', 'peer', { state: 'moved' }, 'homelab')).toBe(
      'homelab holds a newer revision of this review; reload once it arrives',
    )
    expect(unreachableReviewer('new', 'peer', { state: 'fetched' }, 'homelab')).toBeNull()
    expect(unreachableReviewer('approved', 'peer', null, 'homelab')).toBeNull()
    expect(unreachableReviewer('new', null, null, 'here')).toBeNull()
  })

  test('the reviewed-by line says how the reviewer started', () => {
    expect(startedHow('submission')).toBe('started on submission')
    expect(startedHow('operator')).toBe('started by you')
    expect(startedHow(null)).toBeNull()
  })
})

describe('reading the reviewer again', () => {
  const running = view({ state: 'running', session_id: 'r2', started_ms: 5 })

  test('at once when the session it was reading with has ended', () => {
    const control = reviewerControl('new', running)
    expect(rereadReviewer(control, running, false, { id: 'r2', state: 'closed' })).toBe('now')
    expect(rereadReviewer(control, running, false, { id: 'r2', state: 'killed_budget' })).toBe('now')
  })

  test('only after a pause while it is still running', () => {
    const control = reviewerControl('new', running)
    expect(rereadReviewer(control, running, false, { id: 'r2', state: 'running' })).toBe('later')
    expect(rereadReviewer(control, running, false, undefined)).toBe('later')
  })

  test('only after a pause while a new one starts beside the last, ended one', () => {
    // Retry or Review again, or an external candidate's files still being
    // kept: the review still names the reviewer that ended.
    const done = view({ state: 'done', session_id: 'r1', verdict_revision: 1 })
    const failed = view({ state: 'failed', session_id: 'r1', reason: 'out of budget' })
    for (const v of [done, failed]) {
      const control = reviewerControl('new', v, true)
      expect(control.kind).toBe('running')
      expect(rereadReviewer(control, v, true, { id: 'r1', state: 'closed' })).toBe('later')
    }
    // Nor while the node says one is starting on a reviewer it still names.
    const starting = view({ state: 'running', session_id: 'r1' })
    expect(rereadReviewer(reviewerControl('new', starting, true), starting, true, { id: 'r1', state: 'failed' })).toBe(
      'later',
    )
  })

  test('not at all when nothing is starting or running', () => {
    const done = view({ state: 'done', session_id: 'r1' })
    expect(rereadReviewer(reviewerControl('new', done), done, false, { id: 'r1', state: 'closed' })).toBeNull()
  })
})

describe("reading a peer's reviewer again", () => {
  test('a poll that failed, or came back without the owner, lost it', () => {
    expect(lostOwner(false, { state: 'fetched' })).toBe(true)
    expect(lostOwner(true, { state: 'unreachable', reason: 'gone' })).toBe(true)
    expect(lostOwner(true, { state: 'moved' })).toBe(true)
    expect(lostOwner(true, null)).toBe(true)
    expect(lostOwner(true, { state: 'fetched' })).toBe(false)
  })

  test('keeps going while the owner it lost is said to be away, until it is read again', () => {
    const away = "Reviewer runs on homelab; it can't be reached from here right now"
    // A poll lost the owner mid-run: the control is hidden, the page still reads.
    expect(rereadPeer(true, null, true, away)).toBe('later')
    expect(rereadPeer(true, 'later', true, away)).toBe('later')
    // Read again, and the owner answers: the poll stops.
    expect(rereadPeer(true, null, false, null)).toBeNull()
    // Away on load, with no reviewer seen running: nothing to follow.
    expect(rereadPeer(true, null, false, away)).toBeNull()
  })

  test("never polls a peer's running reviewer: its owner pushes what changes", () => {
    expect(rereadPeer(true, 'now', false, null)).toBeNull()
    expect(rereadPeer(true, 'later', false, null)).toBeNull()
  })

  test("reads this node's own reviewer at its pace", () => {
    expect(rereadPeer(false, 'now', false, null)).toBe('now')
    expect(rereadPeer(false, 'later', false, null)).toBe('later')
    expect(rereadPeer(false, null, true, 'away')).toBeNull()
  })

  test('renews a watch well inside the two-minute lease', () => {
    expect(WATCH_RENEW_MS).toBeLessThan(120_000 / 2)
  })
})

describe('a reviewer poll that fails', () => {
  test('is retried at once only when nothing has failed, then further off each time', () => {
    expect(rereadDelay('now', 0)).toBe(0)
    expect(rereadDelay('later', 0)).toBe(3000)
    expect(rereadDelay('now', 1)).toBe(3000)
    expect(rereadDelay('now', 2)).toBe(6000)
    expect(rereadDelay('later', 3)).toBe(12000)
    expect(rereadDelay('now', 20)).toBe(30000)
  })
})

describe('what a verdict rests on', () => {
  test('is said in the card’s words', () => {
    expect(basisLabel('ran_checks')).toBe('ran the checks')
    expect(basisLabel('cited_evidence')).toBe('cited evidence')
    expect(basisLabel('diff_only')).toBe('diff only')
  })

  test('is left unsaid for a verdict that did not say it', () => {
    expect(basisLabel(undefined)).toBeNull()
    expect(basisLabel(null)).toBeNull()
    expect(basisLabel('vibes')).toBeNull()
  })
})

describe('checksState', () => {
  test('says checks the node is still running as running, not as failed', () => {
    expect(checksState([{ ok: false, outcome: 'running' }])).toBe('running')
  })
  test('says whether every check passed', () => {
    expect(checksState([])).toBeNull()
    expect(checksState([{ ok: false, outcome: 'none' }])).toBeNull()
    expect(checksState([{ ok: false, outcome: 'none' }, { ok: false, outcome: 'failed' }])).toBe('failed')
    expect(checksState([{ ok: true }, { ok: true, outcome: 'passed' }])).toBe('passed')
    expect(checksState([{ ok: true }, { ok: false, outcome: 'failed' }])).toBe('failed')
    expect(checksState([{ ok: false, outcome: 'could_not_run' }])).toBe('failed')
  })
})
