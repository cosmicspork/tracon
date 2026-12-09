import { describe, expect, test } from 'bun:test'
import { hasSlots, issueCard, permissionCard, questionCard, type CardContext } from './decision-card'
import type { OperatorIssue, OperatorQuestion, Permission } from './types'

const NOW = 1_800_000_000_000
const nodes = [
  { id: 'self', name: 'laptop', is_self: true, reachable: true },
  { id: 'peer', name: 'work-pod', is_self: false, reachable: true },
  { id: 'away', name: 'homelab', is_self: false, reachable: false },
] as CardContext['nodes']
const ctx: CardContext = { nodes, mesh: null, now: NOW, self: 'self' }

const OPTIONS = JSON.stringify([
  { option_id: 'allow_once', name: 'Allow once', kind: 'allow_once' },
  { option_id: 'reject_once', name: 'Reject', kind: 'reject_once' },
])

const perm = (o: Partial<Permission> & { input?: unknown } = {}): Permission => ({
  id: 'p1',
  session_id: 's1',
  node_id: 'self',
  title: 'issue_create',
  kind: 'tool',
  raw_input: o.input === undefined ? JSON.stringify({ tool: 'issue_create', arguments: { body: 'x'.repeat(200) }, approval_id: 'a1' }) : JSON.stringify(o.input),
  options: OPTIONS,
  state: 'new',
  created_ms: NOW - 60_000,
  expires_ms: NOW + 300_000,
  intent: null,
  ...o,
})

const issue = (o: Partial<OperatorIssue> = {}): OperatorIssue =>
  ({
    id: 'd1',
    title: 'Sessions stall after a restart',
    body: Array.from({ length: 64 }, (_, i) => `SECRET-BODY line ${i}`).join('\n'),
    attachments_json: JSON.stringify([{ name: 'log.txt', content: 'SECRET-ATTACHMENT' }, { name: 'b', content: 'c' }]),
    state: 'draft',
    created_ms: NOW - 120_000,
    session_id: 's1',
    published_url: null,
    published_number: null,
    publish_error: null,
    ...o,
  }) as OperatorIssue

const question = (o: Partial<OperatorQuestion> = {}): OperatorQuestion => ({
  id: 'q1',
  session_id: 's1',
  channel: 'work',
  node_id: 'self',
  prompt: 'Which branch?',
  choices_json: JSON.stringify(['main', 'next']),
  state: 'unanswered',
  answer_json: null,
  created_ms: NOW - 30_000,
  answered_ms: null,
  ...o,
})

describe('the decision card model', () => {
  test('an issue draft opens its page and carries no body text', () => {
    const m = issueCard(issue(), ctx)
    expect(m.href).toBe('/issue-drafts/d1')
    const serialized = JSON.stringify({ ...m, source: null })
    expect(serialized).not.toContain('SECRET-BODY')
    expect(serialized).not.toContain('SECRET-ATTACHMENT')
    expect(m.slots.no?.label).toBe('Discard')
    expect(m.slots.yes?.label).toBe('Publish')
    // An uncertain draft shows only Open.
    const uncertain = issueCard(issue({ state: 'uncertain' }), ctx)
    expect(uncertain.slots.open?.label).toBe('Open')
    expect(uncertain.slots.no).toBeNull()
    expect(uncertain.slots.yes).toBeNull()
  })

  test("a peer's approval opens its page and shows no request", () => {
    const m = permissionCard(perm({ node_id: 'peer' }), ctx)
    expect(m.href).toBe('/approvals/p1')
    expect(m.request).toBeNull()
    expect(m.slots.yes?.disabled).toBeFalsy()
    expect(m.label).toBe('Approval')
  })

  test('a harness permission keeps its request and has no page', () => {
    const m = permissionCard(perm({ kind: 'execute', title: 'cargo test', input: { command: 'cargo test --all' } }), ctx)
    expect(m.href).toBeNull()
    expect(m.slots.open).toBeNull()
    expect(m.request).toContain('cargo test --all')
    expect(m.label).toBe('Permission')
  })

  test('an egress ask keeps its page and its inline answers', () => {
    const options = JSON.stringify([
      { option_id: 'allow_once', name: 'Allow once', kind: 'allow_once' },
      { option_id: 'allow_session', name: 'For this session', kind: 'allow_session' },
      { option_id: 'allow_repo', name: "Save to the repository's egress", kind: 'allow_repo' },
      { option_id: 'reject_once', name: 'Deny', kind: 'reject_once' },
    ])
    const m = permissionCard(perm({ options, input: { tool: 'request_egress', arguments: { host: 'pypi.org' }, approval_id: 'a2' } }), ctx)
    expect(m.label).toBe('Egress')
    expect(m.href).toBe('/approvals/p1')
    expect(m.slots.yes).toMatchObject({ label: 'Allow', title: 'Allow once' })
    expect(m.slots.no?.label).toBe('Deny')
    expect(m.extras.map((a) => a.label)).toEqual(["Save to the repository's egress", 'For this session'])
  })

  test("a peer's preview-first call shows Allow disabled, with the reason", () => {
    const m = permissionCard(perm({ node_id: 'peer', input: { tool: 'sql-review__run', arguments: {}, approval_id: 'a3' } }), ctx)
    expect(m.slots.yes?.disabled).toBe(true)
    expect(m.slots.yes?.reason).toContain('Allow on its page: work-pod')
    expect(m.slots.no?.disabled).toBeFalsy()
  })

  test('a held or lapsed card has no answers and says why', () => {
    const held = permissionCard(perm({ node_id: 'away' }), ctx)
    expect(hasSlots({ slots: { ...held.slots, open: null } })).toBe(false)
    expect(held.why?.text).toBe('node unreachable')
    expect(held.tone).toBe('dim')
    const lapsed = permissionCard(perm({ expires_ms: NOW - 1 }), ctx)
    expect(lapsed.slots.no).toBeNull()
    expect(lapsed.slots.yes).toBeNull()
    expect(lapsed.why?.text).toBe('expired unanswered · nothing ran')
    const heldIssue = issueCard(issue({ held_by: 'away' }), ctx)
    expect(heldIssue.slots.yes).toBeNull()
    expect(heldIssue.why?.text).toBe('node unreachable')
  })

  test('a question carries its prompt and choices, and no slots', () => {
    const m = questionCard(question(), ctx)
    expect(m.reply?.choices).toEqual(['main', 'next'])
    expect(m.reply?.prompt).toBe('Which branch?')
    expect(hasSlots(m)).toBe(false)
    expect(questionCard(question({ choices_json: 'nope' }), ctx).reply?.choices).toEqual([])
    // Withdrawn where it was asked: a peer's needs that peer.
    const elsewhere = questionCard(question({ node_id: 'away' }), ctx)
    expect(elsewhere.reply?.cancelHeld).toBe('node unreachable')
    expect(elsewhere.source).toMatchObject({ kind: 'question', askedOn: 'away' })
  })

  test('answers go to the open, no and yes slots, the rest to extras', () => {
    const options = JSON.stringify([
      { option_id: 'allow_once', name: 'Allow', kind: 'allow_once' },
      { option_id: 'allow_session', name: 'For this session', kind: 'allow_session' },
      { option_id: 'reject_once', name: 'Reject', kind: 'reject_once' },
    ])
    const m = permissionCard(perm({ options }), ctx)
    expect(m.slots.open?.label).toBe('Open')
    expect(m.slots.no).toMatchObject({ id: 'reject_once', style: 'lnk d' })
    expect(m.slots.yes).toMatchObject({ id: 'allow_once', style: 'btn p' })
    expect(m.extras).toEqual([expect.objectContaining({ id: 'allow_session', style: 'lnk' })])
  })
})
