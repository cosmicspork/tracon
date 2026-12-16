// The review list (/reviews): every review this node holds or mirrors, in
// four views (needs a look, open, published, all), newest first, a page at
// a time. A published row carries what the forge says of its change now.

const SELF = '9f31c6a870d24b5e8c1f0a6d3e7b2905a4c8d1e6f0b3a7c2d5e8f1a4b7c0d3e6'
const PEER = '4b8e2d90c1f6a35720e9d4b8a1c5f3e7d0b6a2c8e4f1d7b3a9c5e0f2d8b4a6c1'
const area = 'reviews'

function standing(o = {}) {
  return {
    state: 'open',
    draft: false,
    ci: 'passed',
    ci_on: 'head',
    conflicts: false,
    unread: 0,
    follow_ups: 0,
    looked_ms: -600000,
    needs_look: [],
    ...o,
  }
}

function row(n, o = {}) {
  const at = -n * 3600000
  return {
    id: `0190c8a2-1c4e-7a3b-9d2f-0000000000${String(n).padStart(2, '0')}`,
    node_id: SELF,
    held_here: true,
    reachable: true,
    channel: 'personal',
    session_id: null,
    lane: 'laptop',
    title: 'Clamp the gateway refill at capacity',
    provider: 'github',
    project: 'op/orbit',
    base: 'main',
    branch: 'feat/rate-limits',
    state: 'approved',
    publish_result: `https://github.com/op/orbit/pull/${200 + n}`,
    decided_ms: at,
    created_ms: at - 1800000,
    at_ms: at,
    standing: standing(),
    ...o,
  }
}

const ROWS = [
  row(1, {
    title: 'fix: cap the retry queue at the channel window',
    branch: 'fix/retry-queue-cap',
    session_id: '0190c8a2-1c4e-7a3b-9d2f-6e8b4a2c1f07',
    lane: null,
    standing: standing({ ci: 'failed', needs_look: ['ci_failed'], follow_ups: 1 }),
  }),
  row(2, {
    title: 'feat: per-channel queue metrics',
    branch: 'feat/queue-metrics',
    standing: standing({ unread: 2, needs_look: ['comments'] }),
  }),
  row(3, {
    project: 'op/orbit-docs',
    title: 'docs: the retry default is 5',
    branch: 'docs/retry-default',
    standing: standing({ ci: null, conflicts: true, needs_look: ['conflicts'] }),
  }),
  row(4, {
    state: 'new',
    decided_ms: null,
    publish_result: null,
    standing: null,
    title: 'feat: a review page for every change',
    branch: 'feat/review-page',
  }),
  row(5, { title: 'feat: session cookies survive a node restart', branch: 'feat/session-cookies', standing: standing({ draft: true }) }),
  row(6, { title: 'fix: refuse a start past the channel ceiling in words', standing: standing({ state: 'merged', ci_on: 'base' }) }),
  row(7, {
    title: 'build: move the benchmark to its own job',
    standing: standing({ state: 'merged', ci: 'failed', ci_on: 'base', needs_look: [] }),
  }),
  row(8, {
    node_id: PEER,
    held_here: false,
    reachable: false,
    mirrored_ms: -3 * 86400000,
    channel: 'work',
    title: 'Mirrored from the build box: bump the harness image to 2.5.0 and pin its digest in the recipe',
    branch: 'chore/harness-image-2.5.0-with-a-long-branch-name',
    standing: standing({ state: 'closed' }),
  }),
  row(9, { state: 'rejected', title: 'refactor: one retry module', publish_result: null, standing: null }),
]

/** The page the screen asks for, as the node would answer it. */
const history = ({ query }) => {
  let rows = ROWS
  const view = query.view ?? 'all'
  if (view === 'needs_look') rows = rows.filter((r) => r.standing?.needs_look.length)
  if (view === 'open') rows = rows.filter((r) => ['new', 'claimed', 'revising', 'publishing'].includes(r.state))
  if (view === 'published') rows = rows.filter((r) => r.state === 'approved')
  if (query.source === 'external') rows = rows.filter((r) => !r.session_id)
  if (query.channel) rows = rows.filter((r) => r.channel === query.channel)
  if (query.repo) rows = rows.filter((r) => r.project === query.repo)
  if (query.q) rows = rows.filter((r) => `${r.title} ${r.branch} ${r.publish_result}`.toLowerCase().includes(query.q.toLowerCase()))
  return { reviews: rows, next: query.before || view !== 'all' ? null : '1:more' }
}

export default [
  {
    id: 'reviews-loading',
    area,
    route: '/reviews',
    title: 'The list still loading',
    note: 'The list request never answers: placeholder rows and "Loading reviews", not the empty line.',
    api: { 'GET /api/reviews': () => new Promise(() => {}) },
  },
  {
    id: 'reviews-history',
    area,
    route: '/reviews',
    title: 'Every review, grouped: after publication, open, published, not published',
    since: '#1304',
    note: 'Needs-a-look rows first (CI failed with a follow-up, new comments, a conflict), then open, published (draft, merged with CI on main, merged then main failed, a closed one from an unreachable peer, dimmed), then rejected; Load more below.',
    api: { 'GET /api/reviews': history },
  },
  {
    id: 'reviews-history-needs-look',
    area,
    route: '/reviews',
    title: 'Needs a look',
    api: { 'GET /api/reviews': history },
    act: async (page) => {
      await page.getByRole('radio', { name: 'Needs a look' }).click()
    },
  },
  {
    id: 'reviews-history-external',
    area,
    route: '/reviews',
    title: 'From a harness I ran',
    api: { 'GET /api/reviews': history },
    act: async (page) => {
      await page.getByLabel('from a harness I ran').check()
    },
  },
  {
    id: 'reviews-history-search',
    area,
    route: '/reviews',
    title: 'Found by PR number',
    api: { 'GET /api/reviews': history },
    act: async (page) => {
      await page.getByLabel('Find a review').fill('206')
      await page.waitForTimeout(500)
    },
  },
  {
    id: 'reviews-history-empty',
    area,
    route: '/reviews',
    title: 'No reviews yet',
    api: { 'GET /api/reviews': { reviews: [], next: null } },
  },
  {
    id: 'reviews-history-failed',
    area,
    route: '/reviews',
    title: 'The node failed listing reviews',
    api: { 'GET /api/reviews': { status: 500, body: { error: { code: 500, message: 'database is locked' } } } },
  },
]
