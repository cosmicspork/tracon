import { expect, test } from 'bun:test'
import { authorityLines, repoLabel } from './authorityLines'
import type { ActionStanding, SessionAuthority } from './types'

const action = (name: string, surface: string, verdict: ActionStanding['verdict']): ActionStanding => ({
  name,
  surface,
  verdict,
  rule_id: null,
  reason: null,
  scoped: [],
})

const view = (over: Partial<SessionAuthority> = {}): SessionAuthority => ({
  session_id: 's1',
  channel: 'personal',
  node: { id: 'n', name: 'home', is_self: true, reachable: true, isolation: 'container', failed_check: null, failed_detail: null },
  harness: { id: 'native', expected: '1', found: '1', agent: null, protocol: null },
  image: { runtime: 'podman', execution: 'img', manifest_digest: null },
  access: {
    credentials: ['github'],
    egress: ['crates.io', 'registry.npmjs.org'],
    workspace: '/work',
    workspace_in: 'sandbox',
    repo: '/home/op/.local/share/tracon/repos/github.com/acme/orbit',
    branch: 'fix/retry',
    external_broker: false,
  },
  limits: {
    budget_tokens: 2_000_000,
    tokens_used: 0,
    permission_timeout_secs: 600,
    ceiling: { ceiling: null, usage_today: 0 } as unknown as SessionAuthority['limits']['ceiling'],
  },
  policy: { version: 3, trusted: true, rules: 12 },
  actions: [
    action('doc_write', 'tool', 'allow'),
    action('hora__log_time', 'tool', 'ask'),
    action('jira__delete', 'tool', 'deny'),
    action('submit_review', 'tool', 'allow'),
    action('publish', 'authority', 'ask'),
    action('merge', 'authority', 'deny'),
    action('fetch', 'capability', 'allow'),
    action('git push', 'capability', 'deny'),
  ],
  unattended_commands: [],
  grants: [],
  ...over,
})

test('a managed clone reads as its forge owner and name', () => {
  expect(repoLabel('/home/op/.local/share/tracon/repos/github.com/acme/orbit')).toBe('acme/orbit')
  expect(repoLabel('/s/repos/gitlab.com/group/sub/proj')).toBe('group/sub/proj')
  expect(repoLabel('/work/elsewhere/acme/orbit')).toBe('acme/orbit')
})

test('the lines say what it may and may not do, from the node’s answer', () => {
  const lines = authorityLines(view(), 'execute')
  const may = lines.filter((l) => l.may).map((l) => l.text)
  const mayNot = lines.filter((l) => !l.may).map((l) => l.text)
  expect(may).toEqual([
    'Read and change acme/orbit on fix/retry',
    'Run commands in its sandbox; reach crates.io and registry.npmjs.org',
    'Use the github credential',
    'Fetch from the web without asking',
    'Ask you to publish',
    'Use the tools of hora',
    'Spend up to 2M tokens',
  ])
  expect(mayNot).toEqual(['Merge and git push', 'Use jira__delete', 'Reach any other host without asking'])
})

test('a review session reads, and no egress or policy says so', () => {
  const lines = authorityLines(
    view({
      access: { ...view().access, egress: [], credentials: [] },
      policy: { version: 0, trusted: false, rules: 0 },
      actions: [],
      limits: { ...view().limits, budget_tokens: 0 },
    }),
    'review',
  )
  expect(lines.map((l) => [l.may, l.text])).toEqual([
    [true, 'Read acme/orbit at fix/retry'],
    [true, 'Run commands in its sandbox'],
    [false, 'Reach any host without asking'],
    [false, 'Do anything unasked: no valid signed policy, so every request is asked'],
  ])
})

test('a harness on its own host is said to work there, with no sandbox lines', () => {
  const lines = authorityLines(view({ access: { ...view().access, workspace_in: 'host', workspace: '/home/op/orbit' } }))
  expect(lines.some((l) => l.text === "Work in /home/op/orbit on the harness's own host")).toBe(true)
  expect(lines.some((l) => l.text.includes('sandbox') || l.text.includes('host without asking'))).toBe(false)
})

test('a coordinator directs sessions from a scratch folder, and reads no repository', () => {
  const lines = authorityLines(view({ access: { ...view().access, repo: '', branch: '', egress: [], credentials: [] } }), 'coordinator')
  const may = lines.filter((l) => l.may).map((l) => l.text)
  const not = lines.filter((l) => !l.may).map((l) => l.text)
  expect(may).toContain('Start, read, message and stop sessions on its channel')
  expect(may).toContain('Run commands in an empty scratch folder in its sandbox')
  expect(may.some((t) => t.startsWith('Read and change'))).toBe(false)
  expect(not).toContain('Read a repository, submit a change for review, or answer a card')
  expect(not).toContain('Reach any host without asking')
})

test('the repositories it reads beside its own are named, read-only', () => {
  const read = (repository: string, name: string) => ({ repository, name, reference: null, commit_sha: null })
  const lines = authorityLines(
    view({ access: { ...view().access, also_read: [read('github.com/acme/lib', 'lib'), read('github.com/acme/spec', 'spec')] } }),
    'execute',
  )
  expect(lines[1]).toEqual({ may: true, text: 'Read acme/lib and acme/spec beside it, without changing them' })
})
