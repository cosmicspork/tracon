// The work ledger (/work), one work item (/work/:id) with its links bar and
// continuation, and the composer a work item sends a phase to
// (/?item=…&phase=…) with its readiness banner and preparation preview.
//
// Every item state overrides /api/work (the item page reads it for dependency
// titles), /api/work/:id, and its continuation, so no state leans on the baseline's single item.

import { readFileSync } from 'node:fs'

import { flaky, streamEvent } from '../flaky.mjs'

const baseline = JSON.parse(readFileSync(new URL('../api.json', import.meta.url), 'utf8'))

const M = 60_000
const H = 3_600_000
const D = 86_400_000
const SELF = baseline['/api/node'].id

// Ids as the node mints them: 64 hex characters, so an address names the
// task by id rather than by a name to resolve.
const ID = Object.fromEntries(Object.entries({
  limits: 'b07d13e8a2f94c61',
  retry: '4e2a9c0d71b85f36',
  export: 'c81f5e2b09a4d7e3',
  alert: '9d3b6a1f4c0e8275',
  cookies: '1a6e0f3c8b9d2475',
  metrics: 'e5c72d4190fb3a68',
  docsync: '72f0b9e4a13c6d58',
  mesh: 'f3a8d1c6e72b0954',
  audit: '0c4f9e7a2d61b835',
  long: 'a9e1c4f7b2d06358',
  laned: '6d2b8f0e4a7c1953',
  lanedChild: 'b4e8a1d6f03c7295',
}).map(([k, v]) => [k, v.repeat(4)]))
const SID = {
  plan: '3f9a2c71e0b4d865',
  exec1: '8b4e0d2a6c19f753',
  exec2: 'd27c5f8e1a3b6094',
  run: '6a0f3e9c2b7d1458',
  review: '5c8d2a0f7e4b1963',
  other: '0e7b4c2d9f1a8536',
}

const item = (o) => ({
  id: ID.limits,
  channel: 'personal',
  project_id: 'orbit',
  title: 'Add per-channel rate limits',
  body: '',
  state: 'open',
  priority: 0,
  deps: [],
  discovered_from: null,
  discovered_by_session: null,
  discovered_by_lane: null,
  phase_plan_slug: null,
  closed_by_session: null,
  created_ms: -2 * D,
  updated_ms: -H,
  readiness: { state: 'ready' },
  session_id: null,
  ...o,
})

const session = (o) => ({
  ...baseline['/api/sessions/*'].session,
  node_id: SELF,
  channel: 'personal',
  work_item_id: ID.limits,
  repo_path: '/home/op/src/orbit',
  worktree_path: null,
  branch: 'feat/rate-limits',
  harness_agent: null,
  harness_found: '2.5.0',
  harness_protocol: null,
  review_id: null,
  draft: null,
  state: 'closed',
  end_reason: 'phase_done',
  last_error: null,
  turn_active: 0,
  parent_session: null,
  continued_from: null,
  ...o,
})

const attempt = (o) => ({
  id: SID.plan,
  phase: 'plan',
  model: 'sonnet',
  harness: 'claude',
  state: 'closed',
  end_reason: 'phase_done',
  last_error: null,
  tokens_used: 186_000,
  created_ms: -26 * H,
  continued_from: null,
  parent_session: null,
  archived: false,
  ...o,
})

const continuation = (it, o) => ({
  kind: 'item',
  id: it.id,
  channel: it.channel,
  intent: { title: it.title, body: it.body, source: 'item' },
  attempts: [],
  blockers: [],
  next: { kind: 'start', text: 'Nothing has run yet: plan it.', session_id: null },
  workspace: null,
  decisions: { plan: it.phase_plan_slug, answered: [] },
  evidence: { reviews: [], shown: [] },
  actions: { continue_from: null, abandon: it.state === 'open' },
  ...o,
})

// The node's order: open items by priority desc then age, closed by last update.
const order = (items) => [
  ...items.filter((i) => i.state === 'open').sort((a, b) => b.priority - a.priority || a.created_ms - b.created_ms),
  ...items.filter((i) => i.state !== 'open').sort((a, b) => b.updated_ms - a.updated_ms),
]

// The ledger every item page reads for titles, and the list screen's default.
const ledger = order([
  item({ id: ID.limits, title: 'Add per-channel rate limits', priority: 2, phase_plan_slug: 'plan-rate-limits', created_ms: -2 * D }),
  item({ id: ID.retry, title: 'Retry queue for failed pushes', priority: 1, phase_plan_slug: 'plan-retry-queue', created_ms: -3 * D, session_id: SID.run, updated_ms: -40 * M }),
  item({ id: ID.export, title: 'Nightly export of the docs corpus to object storage', discovered_from: ID.limits, discovered_by_session: SID.exec1, created_ms: -35 * M }),
  item({ id: ID.alert, title: 'Alert when the retry queue stalls', deps: [ID.retry], readiness: { state: 'blocked', by: [{ kind: 'open', id: ID.retry }] }, created_ms: -2 * D }),
  item({ id: ID.mesh, title: 'Mirror review verdicts to the hub', deps: ['5b1e7c3f0a9d2486'], readiness: { state: 'blocked', by: [{ kind: 'unknown', id: '5b1e7c3f0a9d2486' }] }, created_ms: -6 * D }),
  item({ id: ID.metrics, title: 'Metrics rollups per channel', priority: 5, phase_plan_slug: 'plan-metrics-rollups', created_ms: -9 * H }),
  item({ id: ID.cookies, title: 'Session cookies over remember-me tokens', state: 'closed', priority: 1, phase_plan_slug: 'plan-session-cookies', closed_by_session: SID.exec2, readiness: { state: 'closed' }, created_ms: -4 * D, updated_ms: -25 * H }),
  item({ id: ID.docsync, title: 'Sync document edits between peers', state: 'closed', readiness: { state: 'closed' }, created_ms: -12 * D, updated_ms: -8 * D }),
])
const titleOf = Object.fromEntries(ledger.map((i) => [i.id, i]))

const runningSession = session({ id: SID.run, work_item_id: ID.retry, phase: 'execute', state: 'running', end_reason: null, branch: 'feat/retry-queue', tokens_used: 238_000, created_ms: -40 * M, updated_ms: -M })
const sessionsWithRun = [...baseline['/api/sessions'], runningSession]

/** Everything an item page asks for, built around one item. */
function itemApi(it, o = {}) {
  const path = `/api/work/${it.id}`
  const others = ledger.filter((l) => l.id !== it.id)
  return {
    '/api/work': { items: [it, ...others] },
    [path]: {
      item: it,
      sessions: o.sessions ?? [],
      discovered: o.discovered ?? [],
    },
    [`${path}/continuation`]: o.continuation ?? (it === planned ? plannedContinuation : continuation(it)),
    '/api/sessions': sessionsWithRun,
    // The plan document an item links, by its slug.
    'GET /api/docs/personal/*': (req) => planDoc(req.path.split('/').pop()),
    ...(o.api ?? {}),
  }
}

function planDoc(slug) {
  return {
    id: `doc-${slug}`,
    channel: 'personal',
    slug,
    kind: 'plan',
    title: `Plan: ${slug.replace(/^plan-/, '').replace(/-/g, ' ')}`,
    body: '# Plan\n\n1. Read the current path.\n2. Change it behind a test.\n3. Verify with the suite.\n',
    hash: 'a7'.repeat(32),
    format: 'markdown',
    hlc_ms: -26 * H,
    deleted: 0,
    archived: 0,
    created_ms: -26 * H,
    updated_ms: -26 * H,
  }
}

// The planned, worked-on item most panels are shown on.
const planned = item({
  id: ID.limits,
  title: 'Add per-channel rate limits',
  body: 'The gateway refuses over-ceiling calls but nothing smooths bursts.\n\nAdd a token bucket per channel in front of the broker. Keep it in memory; no new table.',
  priority: 2,
  phase_plan_slug: 'plan-rate-limits',
  created_ms: -2 * D,
})
const planSession = session({ id: SID.plan, phase: 'plan', end_reason: 'phase_done', tokens_used: 186_000, budget_tokens: 400_000, created_ms: -26 * H })
const planAttempt = attempt({ id: SID.plan })
const plannedContinuation = continuation(planned, {
  attempts: [planAttempt],
  next: { kind: 'execute', text: 'The plan is written: execute it.', session_id: SID.plan },
  workspace: { id: SID.plan.slice(0, 12), branch: 'feat/rate-limits', session_id: SID.plan },
  actions: { continue_from: SID.plan, abandon: true },
})

// The composer reached from an item. Its readiness banner and preparation
// preview answer for the repository the channel used last.
const readinessAll = {
  channel: 'personal',
  repo: 'github.com/op/orbit',
  investigate: { purpose: 'investigate', ready: true, missing: [], notes: [] },
  verify: { purpose: 'verify', ready: true, missing: [], notes: [] },
  publish: { purpose: 'publish', ready: true, missing: [], notes: [] },
}
const prepClean = {
  repo: '/home/op/src/orbit',
  image: 'ghcr.io/op/orbit-toolchain@sha256:4f1c9e0a7b2d',
  image_source: 'repository toolchain',
  devcontainer_image: null,
  lockfiles: ['Cargo.lock', 'bun.lock'],
  install: 'cargo fetch --locked',
  prepare: ['just spa-build'],
  egress: ['index.crates.io', 'registry.npmjs.org'],
  incompatible: [],
  ready: true,
}
const launchApi = (it, o = {}) => ({
  [`/api/work/${it.id}`]: { item: it, sessions: [], discovered: [] },
  '/api/readiness': o.readiness ?? readinessAll,
  '/api/preparation': o.preparation ?? prepClean,
  ...(o.api ?? {}),
})
// Opens one of the composer bar's popovers (`channel`, `runner`, `model`,
// `mode`, `repo`, `branch`, `budget`).
const openSegment = (key) => async (page) => {
  await page.locator(`.cmp [data-seg="${key}"]`).click()
  await page.waitForTimeout(500)
}
const openDetails = (selector) => async (page) => {
  await page.$$eval(selector, (els) => els.forEach((e) => (e.open = true)))
}

const err = (status, message) => ({ status, body: { error: { code: status, message } } })
const never = () => new Promise(() => {})

const longTitle =
  'Rework the publication path so a review approved on one node publishes from the node that holds the forge credential, with the approved message and branch, and a retry that never double-pushes'
const longUnbroken = 'feat/rework-publication-path-so-approved-reviews-publish-from-the-credential-holding-node-without-double-pushing'

// A repository devcontainer the node would refuse to prepare, beside three it passes over.
const PREP_BLOCKED = {
  repo: '/home/op/src/orbit',
  image: 'mcr.microsoft.com/devcontainers/rust:1-bookworm',
  image_source: 'repository devcontainer',
  devcontainer_image: 'mcr.microsoft.com/devcontainers/rust:1-bookworm',
  lockfiles: ['Cargo.lock', 'package-lock.json'],
  install: 'cargo fetch --locked',
  prepare: [],
  egress: [],
  incompatible: [
    { source: '.devcontainer/devcontainer.json', item: 'image', reason: 'mcr.microsoft.com/devcontainers/rust:1-bookworm is neither pinned to a digest nor in the node\'s approved images', instead: 'the image by digest (`name@sha256:…`), or the [[repo]] entry\'s `image`', blocking: true },
    { source: '.devcontainer/devcontainer.json', item: 'postCreateCommand', reason: 'is a setup hook the repository controls; the node does not run it', instead: "a command in the [[repo]] entry's `prepare`, which runs in the check image with only `egress` reachable", blocking: false },
    { source: '.devcontainer/devcontainer.json', item: 'mounts', reason: 'asks for host paths in the container; the node mounts only the workspace and its cache', instead: null, blocking: false },
    { source: 'package.json', item: 'scripts.postinstall', reason: 'runs during install; preparation installs with scripts off, so it does not run', instead: "a command in the [[repo]] entry's `prepare`, if the project needs it", blocking: false },
  ],
  ready: false,
}

const states = [
  // ---------------------------------------------------------------- ledger
  {
    id: 'work-list',
    area: 'work',
    route: '/tasks',
    title: 'Ledger: ready, blocked, in session, closed',
    note: 'every row state at once: ready with and without a plan, blocked by an open item and by an unknown one, in session with its holder, p5 priority colour, closed count',
    api: { '/api/work': { items: ledger }, '/api/sessions': sessionsWithRun },
  },
  {
    id: 'work-list-closed-shown',
    area: 'work',
    route: '/tasks',
    title: 'Ledger with closed items shown',
    api: { '/api/work': { items: ledger }, '/api/sessions': sessionsWithRun },
    act: async (page) => page.getByRole('button', { name: 'Show' }).click(),
  },
  {
    id: 'work-empty',
    area: 'work',
    route: '/tasks',
    title: 'No work on the channel',
    api: { '/api/work': { items: [] } },
  },
  {
    id: 'work-only-closed',
    area: 'work',
    route: '/tasks',
    title: 'Every item closed',
    note: 'header says 0 open · 2 closed; the empty line reads as if nothing was ever added',
    api: { '/api/work': { items: ledger.filter((i) => i.state === 'closed') } },
  },
  {
    id: 'work-all-blocked',
    area: 'work',
    route: '/tasks',
    title: 'Every open item blocked',
    api: {
      '/api/work': {
        items: [
          ledger.find((i) => i.id === ID.alert),
          ledger.find((i) => i.id === ID.mesh),
          item({ id: ID.audit, title: 'Audit log export', deps: [ID.metrics, ID.audit], readiness: { state: 'blocked', by: [{ kind: 'cycle' }] } }),
        ],
      },
    },
  },
  {
    id: 'work-all-in-session',
    area: 'work',
    route: '/tasks',
    title: 'Every open item already in a session',
    api: { '/api/work': { items: [ledger.find((i) => i.id === ID.retry)] }, '/api/sessions': sessionsWithRun },
  },
  {
    id: 'work-filtered-empty',
    area: 'work',
    route: '/tasks',
    title: 'Switched to a channel with no work',
    note: 'channel select on "work", which has nothing',
    api: { '/api/work': (req) => ({ items: req.query.channel === 'work' ? [] : ledger }) },
    act: async (page) => page.selectOption('.toolbar select[aria-label=Channel]', 'work'),
  },
  {
    id: 'work-many',
    area: 'work',
    route: '/tasks',
    title: 'Forty items, long titles',
    note: 'ellipsis on titles and the detail line; priority column width at p10+',
    api: {
      '/api/work': {
        items: order(Array.from({ length: 40 }, (_, i) => {
          const blocked = i % 7 === 3
          const depId = `${(i + 1).toString(16).padStart(4, '0')}a7c9e2b4d1f6`
          return item({
            id: `${i.toString(16).padStart(4, '0')}f3a8d1c6e72b`,
            title: i % 5 === 0 ? `${longTitle} (${i})` : ['Retry queue for failed pushes', 'Metrics rollups per channel', 'Mirror review verdicts to the hub', 'Keep the verdict bar in reach on long diffs'][i % 4],
            priority: i < 3 ? 12 - i : i % 4,
            phase_plan_slug: i % 2 ? `plan-item-${i}` : null,
            deps: blocked ? [depId] : [],
            readiness: blocked ? { state: 'blocked', by: [{ kind: 'unknown', id: depId }] } : { state: 'ready' },
            discovered_from: i % 6 === 1 ? ID.limits : null,
            created_ms: -(i + 1) * 5 * H,
          })
        })),
      },
    },
  },
  {
    id: 'work-long-unbroken',
    area: 'work',
    route: '/tasks',
    title: 'Unbroken title strings',
    note: 'a title that is one long token; ellipsis must hold on phone',
    api: {
      '/api/work': {
        items: [
          item({ id: ID.long, title: longUnbroken, priority: 3 }),
          item({ id: ID.export, title: `docs-sync:${'x'.repeat(10)}::${'/var/lib/tracon/repos/github.com/op/infra/kubernetes/apps/tracon/hub/values.yaml'}` }),
        ],
      },
    },
  },
  {
    id: 'work-loading',
    area: 'work',
    route: '/tasks',
    title: 'Ledger still loading',
    note: 'The list request held open: says it is loading, with no count and no empty-state copy.',
    api: { '/api/work': never },
  },
  {
    id: 'work-load-error',
    area: 'work',
    route: '/tasks',
    title: 'Ledger failed to load',
    api: { '/api/work': err(500, 'database is locked') },
  },
  {
    id: 'work-load-retried',
    area: 'work',
    route: '/tasks',
    title: 'Ledger failed once, then Retry',
    note: 'The first list request fails; Retry asks again and the ledger replaces the error.',
    api: { '/api/work': { items: ledger }, '/api/sessions': sessionsWithRun },
    init: flaky('/api/work', [1]),
    act: async (page) => {
      await page.getByRole('button', { name: 'Retry' }).click()
      await page.locator('.tr-pill', { hasText: 'ready' }).first().waitFor()
    },
  },
  {
    id: 'work-refresh-error',
    area: 'work',
    route: '/tasks',
    title: 'Ledger loaded, then a refresh failed',
    note: 'A work change on the stream refetches and that request fails: the rows stay, under "Could not refresh work" with a Retry.',
    api: { '/api/work': { items: ledger }, '/api/sessions': sessionsWithRun },
    init: flaky('/api/work', [2]),
    act: async (page) => {
      await page.locator('.tr-pill', { hasText: 'ready' }).first().waitFor()
      await streamEvent(page, 'changes', { type: 'changes', changes: [{ table: 'work_item' }] })
      await page.getByText('Could not refresh work').waitFor()
    },
  },
  {
    id: 'work-new-form',
    area: 'work',
    route: '/tasks',
    title: 'New task form',
    api: { '/api/work': { items: ledger }, '/api/sessions': sessionsWithRun },
    act: async (page) => {
      await page.getByRole('button', { name: 'New task' }).click()
      await page.fill('.new input', 'Cap the retry queue at the same window')
      await page.fill('.new textarea', 'Same token bucket as the gateway. Done when a stalled peer never holds more than 500 pushes.')
      await page.selectOption('.new select', '3')
    },
  },
  {
    id: 'work-new-form-refused',
    area: 'work',
    route: '/tasks',
    title: 'New task refused',
    note: 'an add that fails says "Could not add work" with the node\'s reason',
    api: {
      '/api/work': { items: ledger },
      'POST /api/work': err(409, 'channel personal is archived; it keeps its work and takes no new items'),
      '/api/sessions': sessionsWithRun,
    },
    act: async (page) => {
      await page.getByRole('button', { name: 'New task' }).click()
      await page.fill('.new input', 'Cap the retry queue at the same window')
      await page.getByRole('button', { name: 'Add task' }).click()
    },
  },

  {
    id: 'work-project-tabs',
    area: 'work',
    route: '/tasks',
    title: 'Ledger across projects: tabs with open counts',
    note: 'All, two named projects, one a peer named that this node has no name for (short id), and No project; rows on All carry their project',
    api: {
      '/api/work': {
        items: ledger.map((i, n) =>
          n % 4 === 1 ? { ...i, project_id: 'tracon' } : n % 4 === 2 ? { ...i, project_id: null } : n % 4 === 3 ? { ...i, project_id: '7c1e9a4f02b3d658' } : i,
        ),
      },
      '/api/sessions': sessionsWithRun,
    },
  },
  {
    id: 'work-project-tabs-long',
    area: 'work',
    route: '/tasks',
    title: 'Ledger across projects: two of one name, told apart by long remotes',
    note: 'The tabs scroll sideways and a row\'s project breaks, so neither widens the page on a phone',
    api: {
      '/api/projects': {
        projects: [
          { id: 'hdr-a', name: 'hounddogreading', remote_url: 'github.com/hounddogreading/hounddogreading', open: 2, total: 2 },
          { id: 'hdr-b', name: 'hounddogreading', remote_url: 'gitlab.com/hounddogreading-archive/hounddogreading', open: 1, total: 1 },
          { id: 'tracon', name: 'tracon', remote_url: 'github.com/op/tracon', open: 1, total: 1 },
        ],
        none: { open: 0, total: 0 },
      },
      '/api/work': {
        items: ledger.map((i, n) => ({ ...i, project_id: ['hdr-a', 'hdr-b', 'tracon', 'hdr-a'][n % 4] })),
      },
      '/api/sessions': sessionsWithRun,
    },
  },
  {
    id: 'work-project-tab-open',
    area: 'work',
    route: '/tasks?project=tracon',
    title: 'One project tab open',
    api: {
      '/api/work': { items: ledger.map((i, n) => (n % 2 ? { ...i, project_id: 'tracon' } : i)) },
      '/api/sessions': sessionsWithRun,
    },
  },
  {
    id: 'work-search',
    area: 'work',
    route: '/tasks',
    title: 'Searching the ledger',
    api: { '/api/work': { items: ledger }, '/api/sessions': sessionsWithRun },
    act: async (page) => page.fill('.search', 'retry'),
  },
  {
    id: 'work-search-nothing',
    area: 'work',
    route: '/tasks?q=nothing-like-this',
    title: 'A search nothing matches',
    api: { '/api/work': { items: ledger }, '/api/sessions': sessionsWithRun },
  },

  // ------------------------------------------------------------- an item
  {
    id: 'work-item-new',
    area: 'work',
    route: `/tasks/${ID.export}`,
    title: 'New item: no plan, nothing run',
    since: '#385',
    note: 'continuation says plan it, and nothing else, since Execute is disabled with "needs a plan"; discovered-from line',
    api: itemApi(ledger.find((i) => i.id === ID.export), {
      continuation: continuation(ledger.find((i) => i.id === ID.export), { decisions: { plan: null, answered: [] } }),
    }),
  },
  {
    id: 'work-item-edit',
    area: 'work',
    route: `/tasks/${ID.export}`,
    title: 'Editing an item: title, requirements, priority, project',
    note: 'the requirements box grows with its text up to the viewport, then scrolls inside; editing is desktop-only',
    sizes: ['desktop'],
    full: false,
    api: itemApi({
      ...ledger.find((i) => i.id === ID.export),
      body: Array.from({ length: 60 }, (_, n) => `${n + 1}. Export step ${n + 1}: write the batch, check the checksum, and record where it went.`).join('\n'),
    }),
    act: async (page) => page.getByRole('button', { name: 'Edit' }).click(),
  },
  {
    id: 'work-item-delete-confirm',
    area: 'work',
    route: `/tasks/${ID.export}`,
    title: 'Deleting an item asks once more',
    sizes: ['desktop'],
    api: itemApi(ledger.find((i) => i.id === ID.export)),
    act: async (page) => page.getByRole('button', { name: 'Delete' }).click(),
  },
  // An external harness records work with work_discover from its own worktree:
  // the node binds the item to that worktree's project and names the lane, and
  // no node session is behind it.
  {
    id: 'work-item-discovered-by-lane',
    area: 'work',
    route: `/tasks/${ID.laned}`,
    title: 'Recorded by an external harness, no parent',
    since: '#510',
    note: 'standalone "Discovered by" row naming lane repo:planning; no "Discovered from" row; bound to project orbit like any worktree-bound item',
    api: (() => {
      const it = item({ id: ID.laned, title: 'Split the planning notes into one doc per milestone', discovered_by_lane: 'repo:planning', created_ms: -20 * M })
      return itemApi(it, { continuation: continuation(it, { decisions: { plan: null, answered: [] } }) })
    })(),
  },
  {
    id: 'work-item-discovered-from-by-lane',
    area: 'work',
    route: `/tasks/${ID.lanedChild}`,
    title: 'Recorded by an external harness under a parent',
    since: '#510',
    note: '"Discovered from" row links the parent and ends "· by lane repo:planning"; no session link, since no node session recorded it',
    api: (() => {
      const it = item({ id: ID.lanedChild, title: 'Link each milestone doc from the roadmap', discovered_from: ID.limits, discovered_by_lane: 'repo:planning', created_ms: -15 * M })
      return itemApi(it, { continuation: continuation(it, { decisions: { plan: null, answered: [] } }) })
    })(),
  },
  {
    id: 'work-item-planned',
    area: 'work',
    route: `/tasks/${ID.limits}`,
    title: 'Planned item',
    since: '#385',
    note: 'continuation "The plan is written: execute it." — the node offers continue_from the plan session, so the primary button is Continue, which the node carries on as an execute session in the plan\'s workspace. Links bar: Plan doc and the plan session',
    api: itemApi(planned, {
      sessions: [planSession],
      continuation: continuation(planned, {
        attempts: [planAttempt],
        next: { kind: 'execute', text: 'The plan is written: execute it.', session_id: SID.plan },
        workspace: { id: SID.plan.slice(0, 12), branch: 'feat/rate-limits', session_id: SID.plan },
        actions: { continue_from: SID.plan, abandon: true },
      }),
    }),
  },
  {
    id: 'work-item-in-session',
    area: 'work',
    route: `/tasks/${ID.retry}`,
    title: 'In session: a session is working on it',
    since: '#385',
    note: 'continuation "watch" with an Open link; Open session primary action',
    api: (() => {
      const it = ledger.find((i) => i.id === ID.retry)
      return itemApi(it, {
        sessions: [session({ id: SID.plan, work_item_id: it.id, phase: 'plan', created_ms: -3 * D }), runningSession],
        continuation: continuation(it, {
          attempts: [attempt({ id: SID.plan, created_ms: -3 * D }), attempt({ id: SID.run, phase: 'execute', model: 'opus', state: 'running', end_reason: null, tokens_used: 238_000, created_ms: -40 * M })],
          next: { kind: 'watch', text: `Session ${SID.run.slice(0, 8)} is working on it.`, session_id: SID.run },
          workspace: { id: SID.run.slice(0, 12), branch: 'feat/retry-queue', session_id: SID.run },
        }),
      })
    })(),
  },
  {
    id: 'work-item-waiting-on-you',
    area: 'work',
    route: `/tasks/${ID.retry}`,
    title: 'In session, waiting on the operator',
    since: '#385',
    note: 'next kind "answer" (wait-coloured edge), blockers line, decisions already answered',
    api: (() => {
      const it = ledger.find((i) => i.id === ID.retry)
      const s = session({ ...runningSession, state: 'waiting_on_you' })
      return itemApi(it, {
        sessions: [s],
        continuation: continuation(it, {
          attempts: [attempt({ id: SID.run, phase: 'execute', model: 'opus', state: 'waiting_on_you', end_reason: null, tokens_used: 238_000, created_ms: -40 * M })],
          blockers: [`session ${SID.run.slice(0, 8)} waits on 2 answers`],
          next: { kind: 'answer', text: `Session ${SID.run.slice(0, 8)} is waiting on you: 2 requests to answer.`, session_id: SID.run },
          workspace: { id: SID.run.slice(0, 12), branch: 'feat/retry-queue', session_id: SID.run },
          decisions: {
            plan: 'plan-retry-queue',
            answered: [
              { session_id: SID.run, kind: 'permission', asked: 'Bash: cargo nextest run -p tracon-node', answer: 'allow_always', at_ms: -30 * M },
              { session_id: SID.run, kind: 'question', asked: 'Should a push that fails while offline be retried after the device comes back, or dropped after an hour?', answer: 'retry with backoff, give up after 24h', at_ms: -12 * M },
            ],
          },
        }),
      })
    })(),
  },
  {
    id: 'work-item-paused',
    area: 'work',
    route: `/tasks/${ID.retry}`,
    title: 'In session, paused by the node',
    since: '#384',
    note: 'next "resume" with the reason the node paused it',
    api: (() => {
      const it = ledger.find((i) => i.id === ID.retry)
      const s = session({ ...runningSession, state: 'paused', last_error: 'anthropic: usage limit reached until 14:00.' })
      return itemApi(it, {
        sessions: [s],
        continuation: continuation(it, {
          attempts: [attempt({ id: SID.run, phase: 'execute', model: 'opus', state: 'paused', end_reason: null, tokens_used: 238_000, created_ms: -40 * M })],
          blockers: [`session ${SID.run.slice(0, 8)} is paused`],
          next: { kind: 'resume', text: `Session ${SID.run.slice(0, 8)} is paused: anthropic: usage limit reached until 14:00. Resume it or stop it.`, session_id: SID.run },
          workspace: { id: SID.run.slice(0, 12), branch: 'feat/retry-queue', session_id: SID.run },
        }),
      })
    })(),
  },
  {
    id: 'work-item-blocked',
    area: 'work',
    route: `/tasks/${ID.alert}`,
    title: 'Blocked: waits on an open item, an unknown one, and a cycle',
    since: '#385',
    note: 'Waits on list with × removers; continuation "unblock"; Plan/Execute not offered',
    api: (() => {
      const it = item({
        id: ID.alert,
        title: 'Alert when the retry queue stalls',
        deps: [ID.retry, '5b1e7c3f0a9d2486', ID.audit],
        readiness: { state: 'blocked', by: [{ kind: 'open', id: ID.retry }, { kind: 'unknown', id: '5b1e7c3f0a9d2486' }, { kind: 'cycle' }] },
      })
      return itemApi(it, {
        continuation: continuation(it, {
          next: { kind: 'unblock', text: `Waits on “Retry queue for failed pushes” (${ID.retry.slice(0, 8)}), item 5b1e7c3f not seen on this node, a dependency cycle.`, session_id: null },
        }),
      })
    })(),
  },
  {
    id: 'work-item-node-restart',
    area: 'work',
    route: `/tasks/${ID.limits}`,
    title: 'Cut off by a node restart: continue offered',
    since: '#375',
    note: 'Continue primary, Change approach secondary, Abandon; hovering the session in the links bar reads "node restarted"',
    api: itemApi(planned, {
      sessions: [planSession, session({ id: SID.exec1, phase: 'execute', model: 'opus', state: 'closed', end_reason: 'node_restart', tokens_used: 512_000, budget_tokens: 2_000_000, created_ms: -6 * H })],
      continuation: continuation(planned, {
        attempts: [planAttempt, attempt({ id: SID.exec1, phase: 'execute', model: 'opus', end_reason: 'node_restart', tokens_used: 512_000, created_ms: -6 * H })],
        next: { kind: 'continue', text: `Session ${SID.exec1.slice(0, 8)} was cut off by a node restart; continue from its workspace.`, session_id: SID.exec1 },
        workspace: { id: SID.exec1.slice(0, 12), branch: 'feat/rate-limits', session_id: SID.exec1 },
        actions: { continue_from: SID.exec1, abandon: true },
      }),
    }),
  },
  {
    id: 'work-item-failed',
    area: 'work',
    route: `/tasks/${ID.limits}`,
    title: 'Attempt failed: change approach comes first',
    since: '#385',
    note: 'next "change_approach" edge, Change approach primary, no plain Continue; links bar lists three Sessions and Review changes requested',
    api: itemApi(planned, {
      sessions: [
        planSession,
        session({ id: SID.exec1, phase: 'execute', model: 'opus', end_reason: 'node_restart', tokens_used: 512_000, budget_tokens: 2_000_000, created_ms: -6 * H }),
        session({ id: SID.exec2, phase: 'execute', model: 'opus', state: 'failed', end_reason: 'error', last_error: 'tests never passed', tokens_used: 1_204_000, budget_tokens: 2_000_000, continued_from: SID.exec1, created_ms: -3 * H }),
      ],
      continuation: continuation(planned, {
        attempts: [
          planAttempt,
          attempt({ id: SID.exec1, phase: 'execute', model: 'opus', end_reason: 'node_restart', tokens_used: 512_000, created_ms: -6 * H }),
          attempt({ id: SID.exec2, phase: 'execute', model: 'opus', state: 'failed', end_reason: 'error', last_error: 'tests never passed', tokens_used: 1_204_000, continued_from: SID.exec1, created_ms: -3 * H }),
        ],
        next: { kind: 'change_approach', text: `Session ${SID.exec2.slice(0, 8)} failed: tests never passed. Continue with a different approach, or abandon it.`, session_id: SID.exec2 },
        workspace: { id: SID.exec2.slice(0, 12), branch: 'feat/rate-limits', session_id: SID.exec2 },
        evidence: {
          reviews: [
            { id: 'rv-0', session_id: SID.exec2, title: 'feat(gateway): per-channel token buckets', state: 'changes_requested', verdict_reason: 'the limiter writes to disk', publish_result: null, head_sha: 'e4b19c07a2d3', created_ms: -2 * H },
          ],
          shown: [{ id: 'sw-1', session_id: SID.exec2, title: 'Limiter under a 200-call burst', head_sha: '7a0c2e9f41d8', stale: true, created_ms: -150 * M }],
        },
        actions: { continue_from: SID.exec2, abandon: true },
      }),
    }),
  },
  {
    id: 'work-item-change-approach-form',
    area: 'work',
    route: `/tasks/${ID.limits}`,
    title: 'Change approach: direction typed',
    since: '#385',
    api: itemApi(planned, {
      sessions: [planSession, session({ id: SID.exec2, phase: 'execute', model: 'opus', state: 'killed_budget', end_reason: 'budget', tokens_used: 2_000_000, budget_tokens: 2_000_000, created_ms: -3 * H })],
      continuation: continuation(planned, {
        attempts: [planAttempt, attempt({ id: SID.exec2, phase: 'execute', model: 'opus', state: 'killed_budget', end_reason: 'budget', tokens_used: 2_000_000, created_ms: -3 * H })],
        next: { kind: 'change_approach', text: `Session ${SID.exec2.slice(0, 8)} spent its budget. Continue with a different approach, or abandon it.`, session_id: SID.exec2 },
        workspace: { id: SID.exec2.slice(0, 12), branch: 'feat/rate-limits', session_id: SID.exec2 },
        actions: { continue_from: SID.exec2, abandon: true },
      }),
    }),
    act: async (page) => {
      await page.getByRole('button', { name: 'Change approach' }).click()
      await page.fill('textarea[aria-label="New approach"]', 'Stop rewriting the broker. Put the bucket in the gateway in front of it and leave the broker untouched; run only the gateway tests until they pass.')
    },
  },
  {
    id: 'work-item-abandon-confirm',
    area: 'work',
    route: `/tasks/${ID.limits}`,
    title: 'Abandon: the confirm step',
    since: '#385',
    api: itemApi(planned, {
      sessions: [planSession, session({ id: SID.exec2, phase: 'execute', model: 'opus', end_reason: 'harness_exit', tokens_used: 88_000, budget_tokens: 2_000_000, created_ms: -3 * H })],
      continuation: continuation(planned, {
        attempts: [planAttempt, attempt({ id: SID.exec2, phase: 'execute', model: 'opus', end_reason: 'harness_exit', tokens_used: 88_000, created_ms: -3 * H })],
        next: { kind: 'change_approach', text: `Session ${SID.exec2.slice(0, 8)} lost its harness. Continue with a different approach, or abandon it.`, session_id: SID.exec2 },
        actions: { continue_from: SID.exec2, abandon: true },
      }),
    }),
    act: async (page) => {
      await page.getByRole('button', { name: 'Abandon' }).click()
      await page.fill('input[aria-label="Why it is abandoned"]', 'superseded by the gateway rewrite')
    },
  },
  {
    id: 'work-item-continue-refused',
    area: 'work',
    route: `/tasks/${ID.limits}`,
    title: 'Continue refused by the node',
    since: '#385',
    api: itemApi(planned, {
      sessions: [planSession, session({ id: SID.exec1, phase: 'execute', model: 'opus', end_reason: 'node_restart', tokens_used: 512_000, budget_tokens: 2_000_000, created_ms: -6 * H })],
      continuation: continuation(planned, {
        attempts: [planAttempt, attempt({ id: SID.exec1, phase: 'execute', model: 'opus', end_reason: 'node_restart', tokens_used: 512_000, created_ms: -6 * H })],
        next: { kind: 'continue', text: `Session ${SID.exec1.slice(0, 8)} was cut off by a node restart; continue from its workspace.`, session_id: SID.exec1 },
        actions: { continue_from: SID.exec1, abandon: true },
      }),
      api: { 'POST /api/continuation/continue': err(409, 'the workspace of 8b4e0d2a was removed by garbage collection; start a fresh execute session') },
    }),
    act: async (page) => page.getByRole('button', { name: 'Continue', exact: true }).click(),
  },
  {
    id: 'work-item-provider-exhausted',
    area: 'work',
    route: `/tasks/${ID.limits}`,
    title: 'Attempt ended because the provider was exhausted',
    since: '#384',
    note: 'hovering the session in the links bar reads "provider exhausted"; next asks for a change of approach',
    api: itemApi(planned, {
      sessions: [planSession, session({ id: SID.exec1, phase: 'execute', model: 'opus', end_reason: 'provider_exhausted', last_error: 'anthropic: weekly limit reached', tokens_used: 940_000, budget_tokens: 2_000_000, created_ms: -5 * H })],
      continuation: continuation(planned, {
        attempts: [planAttempt, attempt({ id: SID.exec1, phase: 'execute', model: 'opus', end_reason: 'provider_exhausted', last_error: 'anthropic: weekly limit reached', tokens_used: 940_000, created_ms: -5 * H })],
        next: { kind: 'change_approach', text: `Session ${SID.exec1.slice(0, 8)} failed: anthropic: weekly limit reached. Continue with a different approach, or abandon it.`, session_id: SID.exec1 },
        workspace: { id: SID.exec1.slice(0, 12), branch: 'feat/rate-limits', session_id: SID.exec1 },
        actions: { continue_from: SID.exec1, abandon: true },
      }),
    }),
  },
  {
    id: 'work-item-done',
    area: 'work',
    route: `/tasks/${ID.cookies}`,
    title: 'Closed by its session, published',
    since: '#385',
    note: 'green head, Closed by session line, next "done"; links bar with Plan doc (no Task link on its own page), three Sessions, Review published, "PR #212 merged" and the branch; Reopen only',
    api: (() => {
      const it = ledger.find((i) => i.id === ID.cookies)
      return itemApi(it, {
        sessions: [
          session({ id: SID.plan, work_item_id: it.id, phase: 'plan', created_ms: -4 * D }),
          session({ id: SID.exec2, work_item_id: it.id, phase: 'execute', model: 'opus', end_reason: 'item_close', tokens_used: 860_000, budget_tokens: 2_000_000, created_ms: -2 * D }),
          session({ id: SID.review, work_item_id: it.id, phase: 'review', end_reason: 'phase_done', tokens_used: 64_000, budget_tokens: 400_000, created_ms: -30 * H }),
        ],
        discovered: [
          { id: ID.export, title: 'Nightly export of the docs corpus to object storage', state: 'open' },
          { id: ID.docsync, title: 'Sync document edits between peers', state: 'closed' },
        ],
        continuation: continuation(it, {
          attempts: [
            attempt({ id: SID.plan, created_ms: -4 * D }),
            attempt({ id: SID.exec2, phase: 'execute', model: 'opus', end_reason: 'item_close', tokens_used: 860_000, created_ms: -2 * D }),
            attempt({ id: SID.review, phase: 'review', end_reason: 'phase_done', tokens_used: 64_000, created_ms: -30 * H }),
          ],
          next: { kind: 'done', text: 'The item is closed; nothing is left to do.', session_id: null },
          workspace: { id: SID.review.slice(0, 12), branch: 'feat/session-cookies', session_id: SID.review },
          evidence: {
            reviews: [{ id: 'rv-9', session_id: SID.exec2, title: 'feat(auth): session cookies over remember-me tokens', state: 'published', verdict_reason: null, publish_result: 'https://github.com/cosmic-example/orbit/pull/212', forge_state: 'merged', head_sha: '19d4f7a3c0e2', created_ms: -30 * H }],
            shown: [],
          },
          actions: { continue_from: null, abandon: false },
        }),
      })
    })(),
  },
  {
    id: 'work-item-abandoned',
    area: 'work',
    route: `/tasks/${ID.docsync}`,
    title: 'Closed without a session (abandoned)',
    since: '#385',
    api: (() => {
      const it = ledger.find((i) => i.id === ID.docsync)
      return itemApi(it, {
        sessions: [session({ id: SID.exec1, work_item_id: it.id, phase: 'execute', state: 'failed', end_reason: 'error', last_error: 'harness exited with status 137', tokens_used: 40_000, budget_tokens: 400_000, created_ms: -9 * D })],
        continuation: continuation(it, {
          attempts: [attempt({ id: SID.exec1, phase: 'execute', state: 'failed', end_reason: 'error', last_error: 'harness exited with status 137', tokens_used: 40_000, created_ms: -9 * D })],
          next: { kind: 'done', text: 'The item is closed; nothing is left to do.', session_id: null },
          actions: { continue_from: null, abandon: false },
        }),
      })
    })(),
  },
  {
    id: 'work-item-continuation-error',
    area: 'work',
    route: `/tasks/${ID.export}`,
    title: 'Continuation view unavailable',
    since: '#385',
    api: itemApi(ledger.find((i) => i.id === ID.export), {
      api: { [`/api/work/${ID.export}/continuation`]: err(500, 'reading sessions of the item: database is locked') },
    }),
  },
  {
    id: 'work-item-not-found',
    area: 'work',
    route: `/tasks/${'0000deadbeef0000'.repeat(4)}`,
    title: 'No such item',
    api: {
      [`/api/work/${'0000deadbeef0000'.repeat(4)}`]: err(404, `no work item ${'0000deadbeef0000'.repeat(4)}`),
      [`/api/work/${'0000deadbeef0000'.repeat(4)}/continuation`]: err(404, `no work item ${'0000deadbeef0000'.repeat(4)}`),
    },
  },
  {
    id: 'work-item-loading',
    area: 'work',
    route: `/tasks/${ID.limits}`,
    title: 'Item loading',
    api: { [`/api/work/${ID.limits}`]: never, [`/api/work/${ID.limits}/continuation`]: never },
  },
  {
    id: 'work-item-close-refused',
    area: 'work',
    route: `/tasks/${ID.export}`,
    title: 'Closing refused',
    note: 'item actions are desktop-only',
    sizes: ['desktop'],
    api: itemApi(ledger.find((i) => i.id === ID.export), {
      api: { [`POST /api/work/${ID.export}/close`]: err(409, `session ${SID.run.slice(0, 8)} holds this item; stop it before closing`) },
    }),
    act: async (page) => page.getByRole('button', { name: 'Close task', exact: true }).last().click(),
  },
  {
    id: 'work-item-long',
    area: 'work',
    route: `/tasks/${ID.long}`,
    title: 'Long title, body, deps, branch and many attempts',
    since: '#385',
    note: 'wrapping of the head, Waits on list, the links bar wrapping its sessions and long branch, and the discovered chain',
    api: (() => {
      const deps = ledger.filter((l) => l.state === 'open' && l.id !== ID.long).map((l) => l.id)
      const it = item({
        id: ID.long,
        title: longTitle,
        body: `${longTitle}.\n\nDone looks like: a review approved on any node publishes once, from the node with the credential.\nMust not touch: the review schema, the mirror protocol.\n\nTrace: ${'/var/lib/tracon/state/sessions/'.repeat(4)}publish.log`,
        priority: 9,
        deps,
        readiness: { state: 'blocked', by: deps.map((id) => ({ kind: 'open', id })) },
        phase_plan_slug: 'plan-rework-publication-path-from-the-credential-holding-node',
        discovered_from: ID.limits,
        discovered_by_session: SID.exec1,
      })
      const attempts = Array.from({ length: 9 }, (_, i) =>
        attempt({
          id: `${i}${SID.exec1.slice(1)}`,
          phase: i === 0 ? 'plan' : 'execute',
          model: i % 2 ? 'claude-opus-4-1-20250805' : 'sonnet',
          end_reason: i === 8 ? 'error' : i === 0 ? 'phase_done' : ['node_restart', 'budget', 'detached', 'killed_user'][i % 4],
          last_error: i === 8 ? `tool call failed: ${longUnbroken}` : null,
          tokens_used: 120_000 * (i + 1),
          continued_from: i > 0 ? `${i - 1}${SID.exec1.slice(1)}` : null,
          created_ms: -(10 - i) * H,
        }),
      )
      return itemApi(it, {
        sessions: attempts.map((a) => session({ id: a.id, work_item_id: it.id, phase: a.phase, end_reason: a.end_reason, tokens_used: a.tokens_used, budget_tokens: 2_000_000, created_ms: a.created_ms })),
        discovered: Array.from({ length: 6 }, (_, i) => ({ id: `${i}c4f9e7a2d61b835`, title: i % 2 ? longTitle : 'Follow-up: retry a publish that timed out', state: i % 3 ? 'open' : 'closed' })),
        continuation: continuation(it, {
          attempts,
          next: { kind: 'unblock', text: `Waits on ${deps.map((d) => `“${titleOf[d].title}” (${d.slice(0, 8)})`).join(', ')}.`, session_id: attempts[8].id },
          workspace: { id: attempts[8].id.slice(0, 12), branch: longUnbroken, session_id: attempts[8].id },
          actions: { continue_from: attempts[8].id, abandon: true },
        }),
      })
    })(),
  },

  // ------------------------------------------------- launching from an item
  {
    id: 'work-launch-plan',
    area: 'work',
    route: `/?item=${ID.export}&phase=plan`,
    title: 'Launch a plan from an item, repository popover open',
    since: '#387',
    note: 'item header in the composer, no readiness line (all ready), preparation line in the repository popover, mode segment',
    api: launchApi(ledger.find((i) => i.id === ID.export)),
    act: openSegment('repo'),
  },
  {
    id: 'work-launch-needs-plan',
    area: 'work',
    route: `/?item=${ID.export}&phase=execute`,
    title: 'Execute asked of an item with no plan',
    note: 'Start disabled; the crit line in the box and in the mode popover',
    api: launchApi(ledger.find((i) => i.id === ID.export)),
    act: openSegment('mode'),
  },
  {
    id: 'work-launch-needs-plan-collapsed',
    area: 'work',
    route: `/?item=${ID.export}&phase=execute`,
    title: 'Execute asked of an item with no plan, no popover open',
    note: 'Start is disabled; the reason is the red line at the top of the box.',
    api: launchApi(ledger.find((i) => i.id === ID.export)),
  },
  {
    id: 'work-launch-readiness-gaps',
    area: 'work',
    route: `/?item=${ID.limits}&phase=execute`,
    title: 'Launch: verify and publish not ready',
    since: '#387',
    note: 'readiness note at the top of the composer box: each gap once under the first path it stops, with where to close it',
    api: launchApi(planned, {
      readiness: {
        channel: 'personal',
        repo: 'github.com/op/orbit',
        investigate: { purpose: 'investigate', ready: true, missing: [], notes: [] },
        verify: {
          purpose: 'verify',
          ready: false,
          missing: [{ key: 'checks', message: 'no required checks; add `checks` to its [[repo]] entry' }],
          notes: [{ key: 'image', message: 'checks run in the harness image (ghcr.io/cosmicspork/tracon-harness-claude:2.5.0)' }],
        },
        publish: {
          purpose: 'publish',
          ready: false,
          missing: [
            { key: 'checks', message: 'no required checks; add `checks` to its [[repo]] entry' },
            { key: 'credential', message: 'GitHub credential `github`: not bound to channel personal on this node' },
          ],
          notes: [],
        },
      },
    }),
    act: async (page) => page.locator('[data-testid=readiness]').waitFor(),
  },
  {
    id: 'work-launch-not-investigable',
    area: 'work',
    route: `/?item=${ID.limits}&phase=execute`,
    title: 'Launch: nothing ready (node degraded)',
    since: '#387',
    note: 'Start stays "Start" and is disabled, described by the repository segment; the readiness banner says why.',
    api: launchApi(planned, {
      readiness: {
        channel: 'personal',
        repo: 'github.com/op/orbit',
        investigate: {
          purpose: 'investigate',
          ready: false,
          missing: [
            { key: 'launch', message: 'this node is degraded: the gateway container is not running' },
          ],
          notes: [{ key: 'repo', message: 'github.com/op/orbit is not cloned yet (will clone)' }],
        },
        verify: { purpose: 'verify', ready: false, missing: [{ key: 'launch', message: 'this node is degraded: the gateway container is not running' }], notes: [] },
        publish: {
          purpose: 'publish',
          ready: false,
          missing: [
            { key: 'launch', message: 'this node is degraded: the gateway container is not running' },
            { key: 'remote', message: 'no `origin` remote' },
          ],
          notes: [],
        },
      },
    }),
    act: async (page) => page.locator('[data-testid=readiness]').waitFor(),
  },
  {
    id: 'work-launch-preparation-incompatible',
    area: 'work',
    route: `/?item=${ID.limits}&phase=execute`,
    title: 'Launch: preparation would refuse the devcontainer',
    since: '#388',
    note: 'preparation line, crit summary when blocking, each incompatibility with where its work belongs; Start stays "Start" and is disabled, described by the preparation banner',
    api: launchApi(planned, {
      preparation: PREP_BLOCKED,
    }),
    act: async (page) => {
      await openSegment('repo')(page)
      await openDetails('.prep details')(page)
    },
  },
  {
    id: 'work-launch-preparation-blocked-closed',
    area: 'work',
    route: `/?item=${ID.limits}&phase=execute`,
    title: 'Launch: preparation would refuse, no popover open',
    note: 'Start is disabled and the first thing that would stop preparation is a red line at the top of the box, with a link that opens the repository popover.',
    api: launchApi(planned, { preparation: PREP_BLOCKED }),
  },
  {
    id: 'work-launch-start-refused',
    area: 'work',
    route: `/?item=${ID.limits}&phase=execute`,
    title: 'Launch refused by the node',
    api: launchApi(planned, {
      api: { 'POST /api/sessions': err(409, `session ${SID.run.slice(0, 8)} already holds work item ${ID.limits.slice(0, 8)}`) },
    }),
    act: async (page) => {
      await page.getByRole('button', { name: 'Start execute' }).click()
    },
  },
]

// An act that fills a field scrolls the page; the shot is taken from the top
// so the sticky sidebar is not caught halfway down a full-page capture.
export default states.map((st) =>
  st.act
    ? {
        ...st,
        act: async (page, ctx) => {
          await st.act(page, ctx)
          await page.evaluate(() => window.scrollTo(0, 0))
        },
      }
    : st,
)
