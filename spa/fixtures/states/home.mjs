// Home and the shell around it: the rail and its footer, the phone's mark, every
// banner App.svelte can raise, each card the home's lanes render, the
// first-run guide and setup checklist, readiness under the composer, plus the
// login gate, a device approval, /nodes/enroll, the desktop app's setup page,
// and the two Settings cards (this device's push enrollment, hub summaries) the
// home links to.
//
// The baseline's ended sessions say `state: "ended"`, which is not a session
// state (types.ts `SessionState`); their rows lose the kind label and show an
// age instead of a duration. Every state here serves its own queue and
// session list with `closed`.

const SELF = '9f31c6a870d24b5e8c1f0a6d3e7b2905a4c8d1e6f0b3a7c2d5e8f1a4b7c0d3e6'
const PEER = '4b8e2d90c1f6a35720e9d4b8a1c5f3e7d0b6a2c8e4f1d7b3a9c5e0f2d8b4a6c1'
const PEER2 = 'c7d1e4a09b3f6852d0e7a4c1b8f5e2d9a6c3b0f7e4d1a8c5b2f9e6d3a0c7b4e1'

const anthropic = (channels = ['personal', 'work'], o = {}) => ({
  name: 'anthropic',
  state: 'connected',
  kind: 'oauth',
  can_login: true,
  url: null,
  error: null,
  identity: 'op@example.com',
  expires_ms: 5400000,
  channels,
  updated_ms: -3600000,
  ...o,
})

// Every runtime the serving node's build carries, as its own row lists them.
const KNOWN_RUNTIMES = [
  { runtime: 'podman', title: 'podman', about: "Rootless Podman on the node's own machine: each sandbox a container.", tier: 'container' },
  { runtime: 'apple', title: 'Apple container', about: "Apple's container CLI on the node's Mac: each sandbox a lightweight VM of its own.", tier: 'microvm' },
  { runtime: 'kubernetes', title: 'Kubernetes pod', about: "The node's cluster: each sandbox a pod of its own, with no privileges.", tier: 'container' },
]

const node = (o = {}) => ({
  id: SELF,
  name: 'laptop',
  state: 'ready',
  failed_check: null,
  failed_detail: null,
  harness: { id: 'claude', pinned: '2.5.0', found: '2.5.0', mismatch: false },
  models: [
    { value: 'sonnet', name: 'Sonnet' },
    { value: 'opus', name: 'Opus' },
  ],
  checked_at_ms: -420000,
  is_self: true,
  reachable: true,
  last_seen_ms: null,
  loopback: true,
  default_channel: 'personal',
  application_version: '0.29.0',
  providers: [anthropic()],
  known_runtimes: KNOWN_RUNTIMES,
  ...o,
})

/** A node's own Kubernetes pods, small. */
const LIMITED = [
  { runtime: 'kubernetes', tier: 'container', default: true, cpu: 1, memory_bytes: 2 * 2 ** 30, disk_bytes: 10 * 2 ** 30, max_sessions: 2, ready: true, limits: true },
]

/** A newer peer's runtime this build carries no driver for, as the peer's row names it. */
const SPRITES = {
  runtime: 'sprites',
  tier: 'microvm',
  default: true,
  title: 'Fly Sprites',
  about: 'A Fly.io Sprite for each sandbox: a microVM that keeps its disk between runs.',
  cpu: 2,
  memory_bytes: 4 * 2 ** 30,
  max_sessions: 4,
  ready: true,
  limits: true,
}

const peer = (o = {}) =>
  node({
    id: PEER,
    name: 'work-pod',
    checked_at_ms: -60000,
    is_self: false,
    reachable: true,
    last_seen_ms: -22000,
    loopback: undefined,
    default_channel: undefined,
    known_runtimes: undefined,
    providers: [anthropic(['work'], { expires_ms: 4100000, updated_ms: -86400000 })],
    ...o,
  })

const mesh = (hub = { state: 'connected' }, o = {}) => ({
  hub,
  hub_url: 'https://hub.example.net',
  node_id: SELF,
  fingerprint: 'SHA256:q3J8n0xZ5kTt1bYw2c9dVmR4hL7sPeAa6fGuKiNo0Ew',
  last_ok_ms: -4000,
  queued: 0,
  delivered_since_reconnect: 0,
  undecryptable: 0,
  held: 0,
  last_error: null,
  last_refusal: null,
  ...o,
})

const channel = (name, nodes, o = {}) => ({
  name,
  nodes,
  bindings: { phases: { plan: { model: 'sonnet' }, execute: { model: 'opus' } } },
  ceiling: { usage_today: 412000, ceiling: 4000000, state: 'under' },
  archived: null,
  ...o,
})

const CHANNELS = [
  channel('personal', [SELF, PEER]),
  channel('work', [PEER], {
    bindings: { phases: { review: { model: 'opus' } } },
    ceiling: { usage_today: 1660000, ceiling: 2000000, state: 'near' },
  }),
]

const PROVIDERS = [
  anthropic(),
  {
    name: 'openai',
    state: 'disconnected',
    kind: null,
    can_login: false,
    url: null,
    error: null,
    identity: null,
    expires_ms: null,
    channels: [],
    updated_ms: null,
  },
]

const session = (o) => ({
  node_id: SELF,
  channel: 'personal',
  work_item_id: null,
  repo_path: '/home/op/src/orbit',
  worktree_path: `/var/lib/tracon/worktrees/${o.id}`,
  harness_id: 'claude',
  harness_version: '2.5.0',
  harness_agent: 'claude-code',
  harness_found: '2.5.0',
  harness_protocol: '1',
  model: 'sonnet',
  phase: 'execute',
  policy_version: 12,
  review_id: null,
  budget_tokens: 2000000,
  tokens_used: 412000,
  cost_usd: 2.87,
  context_used: null,
  context_size: null,
  state: 'running',
  end_reason: null,
  last_error: null,
  turn_active: 0,
  draft: null,
  created_ms: -2700000,
  updated_ms: -140000,
  archived_ms: null,
  ...o,
})

const S_RUN = session({
  id: 's-run',
  work_item_id: 'wi-2',
  branch: 'feat/rate-limits',
  state: 'waiting_on_you',
  context_used: 84000,
  context_size: 200000,
})
const S_PLAN = session({
  id: 's-plan',
  node_id: PEER,
  channel: 'work',
  work_item_id: 'wi-6',
  repo_path: '/srv/repos/platform/orbit',
  branch: 'feat/queue-metrics',
  review_id: 'rev-1',
  tokens_used: 918000,
  cost_usd: 6.4,
  state: 'closed',
  end_reason: 'phase_done',
  created_ms: -10800000,
  updated_ms: -1560000,
})
const S_OLD = session({
  id: 's-old',
  work_item_id: 'wi-1',
  branch: 'feat/session-cookies',
  tokens_used: 1240000,
  cost_usd: 8.9,
  state: 'closed',
  end_reason: 'item_close',
  created_ms: -93600000,
  updated_ms: -90000000,
})

const queue = (o = {}) => ({ waiting: [], reviews: [], promotions: [], running: [], ended: [], ...o })
const sessionsOf = (q) => [...q.running, ...q.ended]

const permission = (o = {}) => ({
  id: 'perm-1',
  session_id: 's-run',
  node_id: SELF,
  title: 'Bash: just test',
  kind: 'execute',
  raw_input: JSON.stringify({ command: 'just test', cwd: '/work' }),
  options: JSON.stringify([
    { option_id: 'allow_once', name: 'Allow', kind: 'allow_once' },
    { option_id: 'reject_once', name: 'Deny', kind: 'reject_once' },
  ]),
  state: 'new',
  created_ms: -140000,
  expires_ms: 760000,
  intent: {
    channel: 'personal',
    phase: 'execute',
    branch: 'feat/rate-limits',
    session_state: 'waiting_on_you',
  },
  ...o,
})

const CARD_OPTIONS = JSON.stringify([
  { option_id: 'allow_once', name: 'Allow once', kind: 'allow_once' },
  { option_id: 'reject_once', name: 'Reject', kind: 'reject_once' },
  { option_id: 'request_changes', name: 'Request changes', kind: 'request_changes' },
])
const EGRESS_OPTIONS = JSON.stringify([
  { option_id: 'allow_once', name: 'Allow once', kind: 'allow_once' },
  { option_id: 'allow_session', name: 'For this session', kind: 'allow_session' },
  { option_id: 'allow_repo', name: "Save to the repository's egress", kind: 'allow_repo' },
  { option_id: 'reject_once', name: 'Reject', kind: 'reject_once' },
])

const approval = (o = {}) =>
  permission({
    id: 'ap-7c21',
    title: 'pr_comment on op/orbit#212',
    kind: 'tool',
    options: CARD_OPTIONS,
    raw_input: JSON.stringify({
      tool: 'pr_comment',
      arguments: {
        repo: 'op/orbit',
        number: 212,
        body: 'The limiter now keys on the token id rather than the client IP, so two clients behind one NAT no longer share a bucket. Benchmarks are in the PR description.',
      },
      approval_id: 'ap-7c21',
      lane: null,
    }),
    created_ms: -300000,
    expires_ms: 3300000,
    ...o,
  })

const egress = (o = {}) =>
  permission({
    id: 'ap-egress-3',
    title: 'Reach crates.io',
    kind: 'tool',
    options: EGRESS_OPTIONS,
    raw_input: JSON.stringify({
      tool: 'request_egress',
      arguments: { host: 'index.crates.io', reason: 'cargo fetch for the new governor dependency' },
      approval_id: 'ap-egress-3',
      lane: null,
    }),
    created_ms: -60000,
    expires_ms: 840000,
    ...o,
  })

const review = (o = {}) => ({
  id: 'rev-1',
  session_id: 's-plan',
  lane: null,
  node_id: PEER,
  channel: 'work',
  kind: 'pr',
  title: 'Export queue metrics per channel',
  body: 'Adds the per-channel counters the dashboard reads.',
  edited_title: null,
  edited_body: null,
  provider: 'github',
  target: 'op/orbit',
  diff: '',
  files: JSON.stringify(['src/metrics.rs', 'src/gateway.rs']),
  head_sha: '8c4be91',
  base_ref: 'origin/main',
  added: 184,
  removed: 32,
  state: 'new',
  verdict_reason: null,
  publish_result: null,
  claimed_ms: null,
  created_ms: -1560000,
  checks_json: JSON.stringify([{ command: 'just check', ok: true, exit: 0, tail: 'ok', ms: 94000 }]),
  review_session_id: 's-review',
  ai_verdict_json: JSON.stringify({
    verdict: 'approve',
    summary: 'Counters match the ledger; no schema change.',
    findings: [],
    model: 'opus',
    session_id: 's-review',
    at_ms: 0,
  }),
  ...o,
})

const question = (o = {}) => ({
  id: 'q-1',
  session_id: 's-run',
  channel: 'personal',
  node_id: SELF,
  prompt: 'The v1 rate-limit route (`/api/v1/limits`) is still called by the mobile client. Keep it behind the new limiter, or remove it in this change?',
  choices_json: JSON.stringify(['Keep v1 behind the limiter', 'Remove v1 now']),
  request_key: null,
  state: 'unanswered',
  answer_json: null,
  created_ms: -420000,
  answered_ms: null,
  ...o,
})

const issue = (o = {}) => ({
  id: 'iss-4f2a',
  session_id: 's-run',
  channel: 'personal',
  title: 'review_status returns still_waiting after the review was approved',
  body: 'Calling review_status with an approved review id keeps answering still_waiting for ~40 s before reporting approved.\n\nExpected: the verdict as soon as it is recorded.',
  attachments_json: JSON.stringify([
    { name: 'review_status.log', content: '12:04:11 review_status r-91 -> still_waiting\n12:04:56 review_status r-91 -> approved' },
  ]),
  state: 'draft',
  published_url: null,
  published_number: null,
  publish_error: null,
  created_ms: -900000,
  approved_ms: null,
  decided_ms: null,
  discard_reason: null,
  node_id: SELF,
  ...o,
})

// A draft longer than any row should hold: 63 lines and two attachments.
const LONG_ISSUE = issue({
  id: 'iss-long',
  title: 'Snapshot import drops plugin copies whose schema is newer than the reader',
  body: [
    '## What happened',
    '',
    'A node that reads plugin snapshots silently dropped the copy when the owner had moved to a newer `data_schema`.',
    '',
    '## Steps',
    '',
    ...Array.from({ length: 24 }, (_, i) => `${i + 1}. Step ${i + 1}: import snapshot piece ${i + 1} of 24 and check the copy directory.`),
    '',
    '## Log',
    '',
    '```',
    ...Array.from({ length: 24 }, (_, i) => `12:${String(i).padStart(2, '0')}:01 plugin_snapshot piece=${i + 1} schema=4 reader=3 kept_aside=false`),
    '```',
    '',
    '## Expected',
    '',
    'The newer copy is kept aside and the operator is told why the plugin reads stale data.',
  ].join('\n'),
  attachments_json: JSON.stringify([
    { name: 'plugin_snapshot.log', content: '12:00:01 piece 1/24 schema=4\n12:00:02 kept_aside=false' },
    { name: 'manifest.toml', content: '[replica]\ndata_schema = 4' },
  ]),
})

const promotion = (o = {}) => ({
  id: 'p-1',
  channel: 'personal',
  items_json: JSON.stringify([
    { memory_id: 'm-1', kind: 'fact', scope: 'repo', scope_ref: 'op/orbit', body: 'orbit runs its checks with `just check`.', confidence: 0.92, source_session: 's-old', source_node: SELF, created_ms: -90000000 },
    { memory_id: 'm-2', kind: 'lesson', scope: 'repo', scope_ref: 'op/orbit', body: 'Migrations must be reversible; CI runs down then up.', confidence: 0.81, source_session: 's-old', source_node: SELF, created_ms: -90000000 },
    { memory_id: 'm-3', kind: 'lesson', scope: 'channel', scope_ref: null, body: 'Prefer squash merges.', confidence: 0.7, source_session: 's-plan', source_node: PEER, created_ms: -10000000 },
  ]),
  state: 'open',
  verdicts_json: JSON.stringify({ 'm-1': 'promote' }),
  decided_by: null,
  decided_ms: null,
  site: SELF,
  hlc_ms: -3000000,
  created_ms: -3000000,
  ...o,
})

const pathReady = (purpose, missing = [], notes = []) => ({ purpose, ready: missing.length === 0, missing, notes })

/** Readiness answered for whatever repository the composer asks about. */
const readiness = (paths) => (req) => ({
  channel: req.query.channel,
  repo: req.query.repo,
  investigate: pathReady('investigate'),
  verify: pathReady('verify'),
  publish: pathReady('publish'),
  ...paths,
})

const BASE_QUEUE = queue({
  waiting: [permission()],
  reviews: [review()],
  running: [S_RUN],
  ended: [S_PLAN, S_OLD],
})

/** The baseline home, with session states the node actually stores. */
const base = (o = {}) => {
  const q = o['/api/queue'] ?? BASE_QUEUE
  return {
    '/api/node': node(),
    '/api/nodes': [node(), peer()],
    '/api/mesh': mesh(),
    '/api/channels': CHANNELS,
    '/api/providers': PROVIDERS,
    '/api/queue': q,
    '/api/sessions': q.running ? sessionsOf(q) : sessionsOf(BASE_QUEUE),
    '/api/awake': { held: false, reason: null, method: 'logind', error: null, last_suspend: null },
    '/api/readiness': readiness({}),
    // Nothing in the checkout the node would refuse to prepare.
    '/api/preparation': (req) => ({ repo: req.query.repo, image: 'localhost/tracon-claude:2.5.0', image_source: 'harness image', devcontainer_image: null, lockfiles: [], install: null, prepare: [], egress: [], incompatible: [], ready: true }),
    ...o,
  }
}

const never = () => new Promise(() => {})

const APPROVAL = 'dap_7Hq2xV9mK4pL8sN3'
const deviceApproval = (o = {}) => ({
  id: APPROVAL,
  kind: 'sign-in',
  code_tries_left: 3,
  requester_session: null,
  requester_delegated_from: null,
  status: 'pending',
  created_ms: -40000,
  expires_ms: 260000,
  requester_agent: 'tracon desktop 0.37.0 (Linux x86_64)',
  requester_addr: '192.168.1.40',
  action: null,
  summary: null,
  prompt: 'Sign in tracon desktop on 192.168.1.40',
  local: false,
  passkeys: 1,
  relying_party: true,
  same_session: false,
  ...o,
})

// `asleep_ms` is a duration, but the runner stamps every small *_ms value as
// an offset from now; a string body is sent as-is, so stamp `woke_ms` here.
const awake = ({ last_suspend, ...rest }) => () =>
  JSON.stringify({
    ...rest,
    last_suspend: last_suspend && { woke_ms: Date.now() - last_suspend.woke_ago, asleep_ms: last_suspend.asleep_ms },
  })

// A stream the page can be driven through: `window.__stream.emit(frames)`
// dispatches frames as the node's SSE would. `fail` drops the connection
// after it opened, as a node that went away does.
const stream = ({ fail = false } = {}) => `(() => {
  const stamp = (v) => Array.isArray(v) ? v.map(stamp) : v && typeof v === 'object'
    ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, k.endsWith('_ms') && typeof x === 'number' && Math.abs(x) < 1e12 ? Date.now() + x : stamp(x)]))
    : v;
  class Stream extends EventTarget {
    constructor(url) {
      super();
      this.url = url; this.readyState = 0; this.onopen = null; this.onerror = null; this.onmessage = null;
      window.__stream = this;
      setTimeout(() => {
        this.readyState = 1;
        this.onopen && this.onopen(new Event('open'));
        if (${fail}) setTimeout(() => { this.readyState = 0; this.onerror && this.onerror(new Event('error')); }, 150);
      }, 30);
    }
    emit(frames) { for (const f of frames) this.dispatchEvent(new MessageEvent(f.type, { data: JSON.stringify(stamp(f)) })); }
    close() { this.readyState = 2; }
  }
  window.EventSource = Stream;
})()`

// The interface says the connection is lost only once the stream has been
// down for its grace (STREAM_LOST_GRACE_MS, 5s): wait for the banner.
const lost = async (page) => {
  await page.getByText('Connection lost').first().waitFor({ timeout: 9000 })
}

const emit = (frames) => async (page) => {
  await page.evaluate((f) => window.__stream.emit(f), frames)
}

/** Stubs the desktop app's IPC: every setup command answers with `status`. */
const tauri = (status, { reject = null, hang = false } = {}) => `(() => {
  globalThis.isTauri = true;
  window.__TAURI_INTERNALS__ = {
    invoke: (cmd) => ${hang ? 'new Promise(() => {})' : reject ? `Promise.reject(${JSON.stringify(reject)})` : `Promise.resolve(${JSON.stringify(status)})`},
    transformCallback: () => 0,
    unregisterCallback: () => {},
    convertFileSrc: (p) => p,
  };
})()`

const setupStatusOf = (o = {}) => ({
  platform: 'linux',
  owner: 'service',
  node_version: '0.29.0',
  sidecar_version: '0.29.0',
  cli_version: '0.29.0',
  cli_path: '/home/op/.local/bin/tracon',
  path_hint: null,
  service_installed: true,
  service_running: true,
  service_failing: false,
  service_error: null,
  podman: '/usr/bin/podman',
  container: null,
  services: null,
  services_error: null,
  no_runtime: null,
  ...o,
})

// The runtime's steps as the desktop app words them (`wrapper/src/setup.rs`).
const boundaryOf = (s) => {
  if (s.no_runtime) return [{ id: 'runtime', title: 'Runtime', detail: s.no_runtime, done: true, blocking: false }]
  if (s.platform !== 'macos') {
    return [
      s.podman
        ? { id: 'podman', title: 'Podman', detail: `Found at \`${s.podman}\`.`, done: true, blocking: true }
        : {
            id: 'podman',
            title: 'Podman',
            detail: 'The boundary the agent runs inside. Install it, then this page picks it up.',
            href: 'https://podman.io/docs/installation',
            hrefLabel: 'Podman installation instructions',
            done: false,
            blocking: true,
          },
    ]
  }
  if (!s.container) {
    return [
      {
        id: 'container',
        title: 'Apple container',
        detail:
          'The boundary the agent runs inside: each sandbox is a lightweight VM. It needs macOS 26 on Apple silicon. Install the signed package, then this page picks it up.',
        href: 'https://github.com/apple/container/releases',
        hrefLabel: 'container releases',
        done: false,
        blocking: true,
      },
    ]
  }
  const found = { id: 'container', title: 'Apple container', detail: `Found at \`${s.container}\`.`, done: true, blocking: true }
  const reason = s.services_error ?? undefined
  const services =
    s.services === 'running'
      ? { id: 'services', title: 'container services', detail: 'Running.', done: true, blocking: true }
      : s.services === 'stopped'
        ? {
            id: 'services',
            title: 'container services',
            detail: 'Not running. Start them, then retry setup. The flag installs the kernel the VMs boot without asking for it.',
            command: 'container system start --enable-kernel-install',
            reason,
            done: false,
            blocking: true,
            retry: true,
          }
        : {
            id: 'services',
            title: 'container services',
            detail: 'Could not tell whether they run: the container CLI may be too old or broken. Resolve it, then retry.',
            command: 'container system status',
            reason,
            done: false,
            blocking: true,
            retry: true,
          }
  return [found, services]
}

const setupStatus = (o = {}) => {
  const s = setupStatusOf(o)
  return { ...s, boundary: boundaryOf(s) }
}

// The rail is sticky; a full-page shot taken after an act scrolled the page
// leaves it floating mid-page. Scroll back first.
const top = (act) => async (page, ctx) => {
  await act(page, ctx)
  await page.evaluate(() => window.scrollTo(0, 0))
}

const clickText = (text) =>
  top(async (page) => {
    await page.getByText(text, { exact: false }).first().click()
  })

/** What Settings fetches beside the cards these states look at. */
const settings = (o = {}) =>
  base({
    '/api/config': { node_name: 'laptop', running: { harness_id: 'claude', harness_version: '2.5.0', node_name: 'laptop' }, external: { enabled: false } },
    '/api/maintenance/data': { total_bytes: 3_412_000_000, kinds: [] },
    '/api/authority/grants': { policy: { version: 12, rules: [], trusted: true }, grants: [] },
    '/api/admin/access': { authenticated: true, token_configured: true, local: true },
    '/api/admin/mesh': {
      local: true,
      inventory_source: 'hub',
      mesh: null,
      members: [],
      channels: [],
      capabilities: {
        invite: true,
        remove_member: true,
        edit_member_channels: { available: false, reason: 'membership is changed by re-inviting the node' },
      },
    },
    ...o,
  })

const LONG_BRANCH = 'feat/replace-the-per-ip-token-bucket-with-a-per-credential-sliding-window-limiter-and-backfill-metrics'
const LONG_REPO = '/home/op/src/clients/acme-corporation/internal-platform-services/monorepo-with-a-very-long-name'

// ---------------------------------------------------------------------------

// The phone's navigation mark (#1263): press, hold and slide from it.
const mark = (page) => page.getByRole('button', { name: 'Navigate' })
const tapMark = async (page) => {
  await mark(page).click()
}
const holdToward = (dx, dy) => async (page) => {
  const box = await mark(page).boundingBox()
  const x = box.x + box.width / 2
  const y = box.y + box.height / 2
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + dx, y + dy, { steps: 8 })
}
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

const leftMark = () => localStorage.setItem('tracon-mark-side', 'left')

export default [
  // --- Home: typical, empty, loading, failures ------------------------------
  {
    id: 'home-populated',
    area: 'home',
    route: '/',
    title: 'Home, typical day',
    note: 'Baseline home with corrected session states: landed rows should read "Reviewed"/"Ended · task closed" and "ran …".',
    api: base(),
  },
  {
    id: 'home-pin-offer',
    area: 'home',
    route: '/',
    title: 'An operator key offered this node, and one offered a peer',
    note: 'This node pins no key: the offer shows its fingerprint, the policy version and the peers\' announcements as not proof, and Accept waits for the compare box. The peer\'s offer can only be rejected here, and links to that node.',
    since: 'feat/pin-offer-card',
    api: base({
      '/api/operator-key/pin-offers': {
        node_id: SELF,
        public_origin: null,
        offers: [
          { from: PEER, name: 'work-pod', fingerprint: '7c1e 9a04 52bd f3e8 0d61 ab27 c95f 3e10', identity: '7c1e'.repeat(16), offered_ms: -420000, policy_version: 12, peers_same: 2, peers_other: 0 },
        ],
      },
      [`/api/nodes/${PEER}/admin/operator-key/pin-offers`]: {
        node_id: PEER,
        public_origin: 'https://work-pod.example.org',
        offers: [
          { from: PEER2, name: 'nas', fingerprint: '1f20 77ac 0e93 b5d4 6c18 2ae9 f047 d3b2', identity: '1f20'.repeat(16), offered_ms: -60000, policy_version: 12, peers_same: 1, peers_other: 1 },
        ],
      },
    }),
  },
  ...(() => {
    // A hub member the signed node list leaves out (#1658): one card for the
    // mesh, raised by the key holder and answerable from any listed node.
    const STRANGER = '0e5a9c3f7b1d4e8a2c6f0b3d7e9a1c5f8b2d4e6a0c3f7b9d1e5a8c2f4b6d0e3a'
    // Times inside `raw_input` are a string the audit does not stamp.
    const at = (ms) => (ms === null ? null : Date.now() + ms)
    const memberCard = (o = {}, a = {}) =>
      permission({
        id: 'mesh-card-1',
        session_id: null,
        node_id: SELF,
        title: 'garage-nuc (0e5a9c3f) is in the hub but not in the node list',
        kind: 'tool',
        options: JSON.stringify([
          { option_id: 'allow_once', name: 'Add to the node list', kind: 'allow_once' },
          { option_id: 'reject_once', name: 'Decline', kind: 'reject_once' },
          { option_id: 'decline_remove', name: 'Decline and remove from the hub', kind: 'reject_once' },
        ]),
        created_ms: -300000,
        expires_ms: 7 * 24 * 3600000,
        intent: { channel: '@mesh', phase: null, branch: null, session_state: null },
        raw_input: JSON.stringify({
          tool: 'mesh_unlisted_member',
          approval_id: 'mesh-card-1',
          arguments: {
            node_id: STRANGER,
            fingerprint: '0e5a 9c3f 7b1d 4e8a 2c6f 0b3d 7e9a 1c5f',
            name: 'garage-nuc',
            x25519_pub: 'aa'.repeat(32),
            binding: 'valid',
            held: { count: 14, first_ms: at(-280000), last_ms: at(-20000), as_of_ms: at(-300000) },
            hub: { admitted_by: PEER, admitted_by_line: `work-pod (${PEER.slice(0, 16)})`, admitted_ms: at(-900000), connected: true, last_seen_ms: at(-20000), channels: ['@mesh', 'work'] },
            removable: false,
            ...a,
          },
        }),
        ...o,
      })
    const admitCard = (o = {}) =>
      permission({
        id: 'mesh-card-2',
        session_id: null,
        node_id: SELF,
        title: 'ci-runner-03 answered invitation 7KQ4 M2XA',
        kind: 'tool',
        options: JSON.stringify([
          { option_id: 'allow_once', name: 'Admit', kind: 'allow_once' },
          { option_id: 'reject_once', name: 'Reject', kind: 'reject_once' },
        ]),
        created_ms: -60000,
        expires_ms: 510000,
        intent: { channel: '@mesh', phase: null, branch: null, session_state: null },
        raw_input: JSON.stringify({
          tool: 'mesh_admit',
          approval_id: 'mesh-card-2',
          arguments: {
            code: '7KQ4M2XA',
            display_code: '7KQ4 M2XA',
            node_id: STRANGER,
            name: 'ci-runner-03',
            facts: 'x86_64 linux',
            fingerprint: '0e5a 9c3f 7b1d 4e8a 2c6f 0b3d 7e9a 1c5f',
            own_fingerprint: '9f31 c6a8 70d2 4b5e 8c1f 0a6d 3e7b 2905',
            channels: ['work'],
            deadline_ms: at(510000),
          },
        }),
        ...o,
      })
    const signIn = (i, ageMs, tries = 3) => ({
      id: `req-${i}`,
      agent: i === 1 ? 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 tracon-desktop' : 'Mozilla/5.0 (Macintosh; Intel Mac OS X 14_6) Safari/605.1.15',
      addr: i === 1 ? '198.51.100.20' : '203.0.113.44',
      created_ms: at(-ageMs),
      expires_ms: at(600000 - ageMs),
      tries_left: tries,
    })
    const deviceCard = (tool, args, o = {}) =>
      permission({
        id: tool === 'device_sign_in' ? 'device-card-1' : 'device-card-2',
        session_id: null,
        node_id: SELF,
        title: tool === 'device_sign_in' ? `Windows ask to sign in (${args.requests.length})` : `A window asks you to confirm: ${args.summary}`,
        kind: 'tool',
        options: JSON.stringify(
          tool === 'device_sign_in'
            ? [
                { option_id: 'allow_once', name: 'Approve', kind: 'allow_once' },
                { option_id: 'reject_once', name: 'Deny', kind: 'reject_once' },
                { option_id: 'deny_all', name: 'Deny all', kind: 'reject_once' },
              ]
            : [
                { option_id: 'allow_once', name: 'Approve', kind: 'allow_once' },
                { option_id: 'reject_once', name: 'Deny', kind: 'reject_once' },
              ],
        ),
        created_ms: -240000,
        expires_ms: 540000,
        intent: { channel: '@mesh', phase: null, branch: null, session_state: null },
        raw_input: JSON.stringify({ tool, approval_id: tool === 'device_sign_in' ? 'device-card-1' : 'device-card-2', arguments: args }),
        ...o,
      })
    const signInCard = (o = {}) => deviceCard('device_sign_in', { node_id: o.node_id ?? SELF, requests: [signIn(1, 240000), signIn(2, 60000, 2)] }, o)
    const stepUpCard = (o = {}) =>
      deviceCard(
        'device_step_up',
        {
          node_id: o.node_id ?? SELF,
          request_id: 'req-9',
          action: 'PUT /api/config',
          summary: 'Change node.toml: [spend] infra_usd_per_day 5 → 8',
          requester_session: '3f9a0c71b2e4',
          requester_delegated_from: null,
          agent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 tracon-desktop',
          addr: '198.51.100.20',
          created_ms: at(-90000),
          expires_ms: at(510000),
          tries_left: 3,
        },
        o,
      )
    const state = (id, title, note, card, extra = {}) => ({
      id,
      area: 'home',
      route: '/',
      title,
      note,
      since: 'fix/unlisted-member-card',
      api: base({ '/api/queue': queue({ waiting: [card] }), ...extra }),
    })
    return [
      state(
        'home-unlisted-member',
        'A hub member the node list leaves out, raised here',
        'Its binding is valid, 14 frames held, and the hub says a peer admitted it, marked as the hub\'s word only. Add waits for the compare box; Decline works now.',
        memberCard(),
      ),
      state(
        'home-unlisted-member-env',
        'An unlisted member from the hub\'s start-up list, with no binding',
        'admitted_by env reads as the start-up admit list. With no binding Add is refused and the box is off; Decline and remove from the hub shows only because this node admitted it there.',
        memberCard({}, {
          binding: 'missing',
          held: { count: 0, first_ms: null, last_ms: null, as_of_ms: at(-300000) },
          hub: { admitted_by: 'env', admitted_by_line: "the hub itself, as it started", admitted_ms: at(-86400000), connected: false, last_seen_ms: at(-3600000), channels: [] },
          removable: true,
        }),
      ),
      state(
        'home-unlisted-member-peer',
        'An unlisted member raised by a reachable peer',
        'The card says which node raised it. Answering here carries the operator\'s word to that node.',
        memberCard({ node_id: PEER }),
      ),
      state(
        'home-invitation-answered',
        'A joining node answered an invitation opened here',
        'Both fingerprints, the channels it will be handed and how long it still waits. Admit waits for the compare box (#1653).',
        admitCard(),
      ),
      state(
        'home-invitation-answered-unreachable',
        'An invitation answered on a peer that cannot be reached',
        'Admitting runs on the inviting node, so Admit is not offered; Reject stays and is taken when that node returns.',
        admitCard({ node_id: PEER }),
        { '/api/nodes': [node(), peer({ reachable: false, last_seen_ms: -1500000 })] },
      ),
      state(
        'home-device-sign-in',
        'Two windows ask to sign in to this node',
        'One card for every waiting window (#1657): each with its agent, address, age, expiry and tries left, its own Approve (which asks for the code that window shows) and Deny, and Deny all.',
        signInCard(),
      ),
      {
        ...state(
          'home-device-sign-in-code',
          'Approving a window from its card asks for its code',
          'Approve opens the code field for that window; Approve stays off until eight characters are typed. The card never shows the code.',
          signInCard(),
        ),
        act: async (page) => {
          await page.getByRole('button', { name: 'Approve…' }).first().click()
        },
      },
      state(
        'home-device-step-up',
        'A signed-in window asks to have an admin action confirmed',
        'One card per step-up: the action and summary the node recorded, and the asking session\'s short id.',
        stepUpCard(),
      ),
      state(
        'home-device-sign-in-peer',
        'Windows ask to sign in to a reachable peer',
        'The card names the node that holds the requests. Approving here carries the code and the operator\'s word there.',
        signInCard({ node_id: PEER }),
      ),
      state(
        'home-device-sign-in-unreachable',
        'Windows ask to sign in to a peer that cannot be reached',
        'Approving runs on the node that holds the requests and is never queued, so Approve is not offered; Deny stays and is taken when it returns.',
        signInCard({ node_id: PEER }),
        { '/api/nodes': [node(), peer({ reachable: false, last_seen_ms: -1500000 })] },
      ),
      state(
        'home-unlisted-member-unreachable',
        'An unlisted member raised by a peer that cannot be reached',
        'Both answers sign on the raising node, so neither is offered or queued: the card says it waits for that node.',
        memberCard({ node_id: PEER }),
        { '/api/nodes': [node(), peer({ reachable: false, last_seen_ms: -1500000 })] },
      ),
    ]
  })(),
  {
    id: 'home-records-waiting',
    area: 'home',
    route: '/',
    title: 'Channel records waiting for the operator key',
    note: 'On a node that holds the operator key: a repository setup a peer without the key changed (Keep the channel\'s, Confirm or Decline the peer\'s) and a skill two nodes held differently. Both count as waiting on you.',
    since: 'fix/records-waiting-card',
    api: base({
      '/api/records/waiting': {
        holds_operator_key: true,
        repos: [
          {
            repo: 'github.com/acme/orbit',
            why: 'changed on a node without the operator key',
            record: { channel: 'work', issued_ms: -86400000, entry: { path: 'github.com/acme/orbit', checks: ['just check'], egress: ['crates.io'] }, removed: false },
            proposals: [
              { node: PEER, channel: 'work', entry: { path: 'github.com/acme/orbit', checks: ['just check', 'just lint'], egress: ['crates.io', 'static.rust-lang.org'] }, removed: false, edit: true, made_ms: -700000, received_ms: -600000 },
            ],
          },
        ],
        settings: [
          {
            channel: 'work',
            key: 'manifest/skill/release-notes',
            kind: 'manifest',
            why: 'nodes disagree',
            record: null,
            proposals: [
              { node: SELF, value: { body: 'Write release notes from the merged pull requests, newest first.' }, received_ms: -1800000 },
              { node: PEER, value: { body: 'Write release notes grouped by feat, fix and docs, with links.' }, received_ms: -1700000 },
            ],
          },
        ],
      },
    }),
  },
  {
    id: 'home-transfers-waiting',
    area: 'home',
    route: '/',
    title: 'Session packages waiting to be imported',
    note: 'A move from a peer (its source closes once imported), a fork whose own start failed (with why), and a moved session that spent its budget, which opens the Import panel instead of importing. Each counts as waiting on you.',
    since: 'fix/transfer-card',
    api: base({
      '/api/transfers/waiting': {
        transfers: [
          { id: 't-move', candidate_id: 'c1', kind: 'move', channel: 'personal', origin_node: PEER, source_session: 's-src', branch: 'feat/rate-limit', created_ms: -900000, files: 4, documents: 1, memories: 2, note: 'tests pass; docs left', closes_source: true, start_error: null, import_error: null, needs_panel: null },
          { id: 't-fork', candidate_id: 'c2', kind: 'fork', channel: 'personal', origin_node: PEER, source_session: 's-src2', branch: 'fork/try-sqlite', created_ms: -300000, files: 2, documents: 0, memories: 0, note: '', closes_source: false, start_error: 'no model is bound for the execute phase on personal', import_error: 'no model is bound for the execute phase on personal', needs_panel: null },
          { id: 't-spent', candidate_id: 'c3', kind: 'move', channel: 'personal', origin_node: PEER, source_session: 's-src3', branch: 'chore/deps', created_ms: -60000, files: 1, documents: 0, memories: 0, note: '', closes_source: true, start_error: null, import_error: null, needs_panel: 'the moved session spent its budget (2000000 of 2000000 tokens); name a budget to import it' },
        ],
      },
    }),
  },
  {
    id: 'home-paused-for-you',
    area: 'home',
    route: '/',
    title: 'Sessions the node paused for you, in the decision lane',
    note: 'A sign-in wait (with its deadline and Sign in again), a session held at its token budget (Raise the budget) and a watchdog pause (Resume, Stop) are counted as waiting on you; a session the operator paused is not.',
    since: 'fix/session-paused-push',
    api: base({
      '/api/queue': queue({
        running: [
          session({ id: 's-signin', branch: 'feat/rate-limit', state: 'paused', last_error: 'waiting for a sign-in to Anthropic', paused_for: { source: 'sign_in', reason: 'waiting for a sign-in to Anthropic', at_ms: -1800000, provider: 'anthropic', credential: 'anthropic', node_id: SELF, deadline_ms: 84600000 } }),
          session({ id: 's-budget', branch: 'fix/flaky-retry', state: 'paused', tokens_used: 2000000, budget_tokens: 2000000, last_error: 'reached its token budget (2,000,000 tokens); raise the budget to carry on', paused_for: { source: 'budget', reason: 'reached its token budget (2,000,000 tokens); raise the budget to carry on', at_ms: -600000 } }),
          session({ id: 's-watch', branch: 'chore/deps', state: 'paused', last_error: 'three turns in a row failed; paused on that signal so you can look', paused_for: { source: 'watchdog', reason: 'three turns in a row failed; paused on that signal so you can look', at_ms: -120000 } }),
          session({ id: 's-mine', branch: 'docs/limits', state: 'paused' }),
        ],
      }),
    }),
  },
  {
    id: 'home-coordinator',
    area: 'home',
    route: '/',
    title: 'A coordinator with the sessions it started under it',
    note: 'Running lists the coordinator once, with each session it started indented beneath it; a session no coordinator started keeps its own row.',
    since: 'feat/coordinator',
    api: base({
      '/api/queue': queue({
        running: [
          session({ id: 's-kid-1', branch: 'audit/gateway-retry', repo_path: '/var/lib/tracon/repos/github.com/acme/gateway/repo', state: 'running', turn_active: 1, created_ms: -1400000, updated_ms: -20000 }),
          S_RUN,
          session({ id: 's-coord', phase: 'coordinator', branch: '', repo_path: '', state: 'running', created_ms: -1500000, updated_ms: -60000 }),
          session({ id: 's-kid-2', branch: 'audit/client-retry', repo_path: '/var/lib/tracon/repos/github.com/acme/client/repo', state: 'waiting_on_you', created_ms: -1400000, updated_ms: -95000 }),
        ],
      }),
      '/api/session-starters': {
        starters: [
          { session_id: 's-kid-1', channel: 'personal', caller: 'session:s-coord', label: null, started_ms: -1400000 },
          { session_id: 's-kid-2', channel: 'personal', caller: 'session:s-coord', label: null, started_ms: -1400000 },
        ],
      },
    }),
  },
  {
    id: 'home-composer-coordinator',
    area: 'home',
    route: '/',
    title: 'The composer starting a coordinator, with its two budgets',
    note: 'Choosing coordinator drops the repository, branch and when segments; the budget segment and popover carry its own budget and what its sessions may spend between them.',
    since: 'feat/coordinator',
    api: base(),
    act: async (page) => {
      await page.locator('button.seg', { hasText: 'session' }).first().click()
      await page.locator('button.opt', { hasText: 'coordinator' }).click()
      await page.locator('button.seg', { hasText: 'no cap' }).first().click()
    },
  },
  {
    id: 'home-composer-prefilled',
    area: 'home',
    route: `/#${new URLSearchParams({ title: 'Fix the invoice total', prompt: 'It is rounded twice: once per line, once in the sum.', repository: 'github.com/acme/orbit', origin: 'https://board.example.com/items/42' })}`,
    title: 'The composer filled in by a link from an app',
    note: 'With App links on in Labs, the fragment fills the message box and the repository. The banner says where the text came from and that nothing has started; Clear empties the form.',
    since: '#1681',
    api: base({ '/api/labs': { flags: [{ id: 'app-links', title: 'App links', description: '', added_in: '0.81.0', on: true }], scope: 'mesh', writable: true, refused: null } }),
  },
  {
    id: 'home-composer-also-read',
    area: 'home',
    route: '/',
    title: 'The composer with repositories read beside the session\'s own',
    note: 'The also-reads segment follows the branch; its popover adds a repository by name or URL (with @ref for a branch) and drops one, starting from the repository\'s also_read default.',
    since: 'feat/also-read',
    api: base({ 'GET /api/repos/also-read': { also_read: ['acme/orbit-proto'] } }),
    act: async (page) => {
      await page.locator('button.seg', { hasText: 'also reads' }).first().click()
    },
  },
  {
    id: 'home-composer-runtime-limits',
    area: 'home',
    route: '/',
    title: 'Where it runs: the sandbox with what a session gets, held to what the repository needs',
    note: 'The repository needs 1 GB, which the Kubernetes pod (2 GB) gives: it is offered with its figures and how many run at once. A repository needing more than a node gives is the node picker\'s, in home-composer-node-limits.',
    since: '#1281',
    api: base({
      // The peer serves personal too, so the node segment shows and the
      // runtime with it, though each node has one.
      '/api/nodes': [
        node({ runtimes: LIMITED }),
        peer({ runtimes: [{ runtime: 'podman', tier: 'container', default: true }], providers: [anthropic(['personal', 'work'])] }),
      ],
      'GET /api/repos/needs': { memory_bytes: 2 ** 30, cpu: null },
    }),
    act: async (page) => {
      await page.locator('.cmp [data-seg="runtime"]').click()
    },
  },
  {
    id: 'home-composer-node-limits',
    area: 'home',
    route: '/',
    title: 'Which node: each one with what it can run, before the click',
    note: 'Each node with its default runtime\'s figures under it; work-pod is an older build whose limits are unknown and stays selectable.',
    since: '#1281',
    api: base({
      '/api/nodes': [node({ runtimes: LIMITED }), peer({ runtimes: [{ runtime: 'podman', tier: 'container', default: true }] })],
      'GET /api/repos/needs': { memory_bytes: 6 * 2 ** 30, cpu: null },
    }),
    act: async (page) => {
      await page.locator('.cmp [data-seg="channel"]').click()
      await page.locator('.pop .opt', { hasText: 'work' }).click()
      await page.locator('.cmp [data-seg="runner"]').click()
    },
  },
  {
    id: 'home-composer-runtime-unknown',
    area: 'home',
    route: '/',
    title: 'Where it runs: a peer\'s runtime this build has never heard of',
    note: 'work-pod runs a newer release whose `sprites` runtime this interface knows nothing of: it is named as the peer\'s row names it ("Fly Sprites"), with its tier, figures and readiness, like any other.',
    api: base({
      '/api/nodes': [node({ runtimes: LIMITED }), peer({ runtimes: [SPRITES], providers: [anthropic(['personal', 'work'])] })],
    }),
    act: async (page) => {
      await page.locator('.cmp [data-seg="runner"]').click()
      await page.locator('.pop .opt', { hasText: 'work-pod' }).click()
      await page.locator('.cmp [data-seg="runtime"]').click()
    },
  },
  {
    id: 'home-composer-node-unknown-runtime',
    area: 'home',
    route: '/',
    title: 'Which node: one whose runtime this build has never heard of',
    note: 'The node picker names the peer\'s `sprites` runtime as the peer does, beside this node\'s Kubernetes pod.',
    api: base({
      '/api/nodes': [node({ runtimes: LIMITED }), peer({ runtimes: [SPRITES], providers: [anthropic(['personal', 'work'])] })],
    }),
    act: async (page) => {
      await page.locator('.cmp [data-seg="runner"]').click()
    },
  },
  {
    id: 'home-rail-collapsed',
    area: 'home',
    route: '/',
    title: 'Collapsed rail with waiting badge',
    note: 'The narrow rail: brand mark as the expand button, the waiting count tucked on the Home icon, footer hidden.',
    init: () => localStorage.setItem('tracon-rail', 'narrow'),
    api: base(),
    sizes: ['desktop'],
  },
  {
    id: 'home-empty-first-task',
    area: 'home',
    route: '/',
    title: 'Nothing yet: first task guide',
    note: 'No sessions anywhere: FirstTaskGuide above the composer, local and peer targets.',
    api: base({ '/api/queue': queue() }),
  },
  {
    id: 'home-composer-at-ceiling',
    area: 'home',
    route: '/',
    title: 'Composer at the channel\'s daily ceiling',
    note: 'personal is at its ceiling: the banner says so, the channel and today segments are marked, and Start still reads "Start", disabled and described by the today segment (#1578).',
    api: base({
      '/api/queue': queue(),
      '/api/channels': [
        channel('personal', [SELF, PEER], { ceiling: { usage_today: 4000000, ceiling: 4000000, state: 'at' } }),
        ...CHANNELS.slice(1),
      ],
    }),
  },
  {
    id: 'home-first-task-peer-selected',
    area: 'home',
    route: '/',
    title: 'First task guide, the work channel: a peer runs it',
    note: 'Choosing work, which only work-pod runs: the runner segment appears (the start goes to a peer) and its popover lists both nodes, this one disabled with why. The guide\'s "Budgets, approvals and recovery" is open.',
    api: base({ '/api/queue': queue() }),
    act: async (page) => {
      await page.getByRole('button', { name: 'Budgets, approvals and recovery' }).click()
      await page.locator('.cmp [data-seg="channel"]').click()
      await page.locator('.pop .opt', { hasText: 'work' }).click()
      await page.locator('.cmp [data-seg="runner"]').click()
    },
  },
  {
    id: 'home-first-task-no-local',
    area: 'home',
    route: '/',
    title: 'First task guide, this node cannot run',
    note: 'This node refused isolation, so the peer runs it: the runner segment shows work-pod, and the strip says why this node cannot.',
    api: base({
      '/api/queue': queue(),
      '/api/nodes': [
        node({ state: 'refused', failed_check: 'egress', failed_detail: 'gateway answered on 10.89.0.1:3128 but allowed a direct connection to 1.1.1.1:443' }),
        peer(),
      ],
    }),
  },
  {
    id: 'home-setup-fresh',
    area: 'home',
    route: '/',
    title: 'Setup checklist, fresh node',
    note: 'No provider, no channel, no peer: SetupCard with the local steps outstanding. Check the divider above "Have a node already? Connect laptop to its mesh" (uses --line).',
    api: base({
      '/api/queue': queue(),
      '/api/nodes': [node({ models: [], providers: [] })],
      '/api/channels': [],
      '/api/providers': [],
      '/api/mesh': mesh({ state: 'disabled' }, { hub_url: null, fingerprint: null, last_ok_ms: null }),
    }),
  },
  {
    id: 'home-setup-partial',
    area: 'home',
    route: '/',
    title: 'Setup checklist, two steps left',
    note: 'Provider connected and a channel exists, but this node is not a member and no model is offered to it: the current step carries its button.',
    api: base({
      '/api/queue': queue(),
      '/api/nodes': [node(), peer({ reachable: false, last_seen_ms: -7200000 })],
      '/api/channels': [channel('work', [PEER])],
    }),
  },
  {
    id: 'home-loading',
    area: 'home',
    route: '/',
    title: 'First paint, snapshots still loading',
    note: 'What the home shows before the node answers: placeholder rows and "Loading this node", not the setup checklist.',
    api: {
      '/api/nodes': never,
      '/api/mesh': never,
      '/api/channels': never,
      '/api/queue': never,
      '/api/sessions': never,
      '/api/providers': never,
      '/api/awake': never,
    },
  },
  {
    id: 'home-queue-error',
    area: 'home',
    route: '/',
    title: 'Queue snapshot failed (500)',
    note: 'GET /api/queue answers 500 and every other snapshot succeeds: a banner says what is waiting could not be loaded, with a Retry.',
    api: base({
      '/api/queue': { status: 500, body: { error: { code: 500, message: 'database is locked' } } },
      '/api/sessions': sessionsOf(BASE_QUEUE),
    }),
  },
  {
    id: 'home-channels-error',
    area: 'home',
    route: '/',
    title: 'Channels snapshot failed (500)',
    note: 'Without the channel list the home cannot tell a configured node from a new one: it says it could not load, with a retry, and no setup checklist.',
    api: base({
      '/api/channels': { status: 500, body: { error: { code: 500, message: 'database is locked' } } },
    }),
  },

  // --- Shell banners and footer -------------------------------------------
  {
    id: 'home-awake-held',
    area: 'home',
    route: '/',
    title: 'Footer: keeping the machine awake',
    since: '#379',
    note: 'Rail footer node light; its tooltip carries "keeping awake: 1 session working, 1 permission waiting".',
    api: base({
      '/api/awake': { held: true, reason: '1 session working, 1 permission waiting', method: 'logind', error: null, last_suspend: null },
    }),
    sizes: ['desktop'],
  },
  {
    id: 'home-awake-error-slept',
    area: 'home',
    route: '/',
    title: 'Footer: cannot keep awake, and slept recently',
    since: '#379',
    note: 'The rail foot has no warning lines now: its status light keeps the tone of the work, and that the hold failed and the machine slept 47 min twelve minutes ago is in the light\'s tooltip only.',
    api: base({
      '/api/awake': awake({
        held: false,
        reason: null,
        method: 'logind',
        error: 'could not start systemd-inhibit: No such file or directory (os error 2)',
        last_suspend: { woke_ago: 720000, asleep_ms: 2820000 },
      }),
    }),
    sizes: ['desktop'],
  },
  {
    id: 'home-awake-collapsed',
    area: 'home',
    route: '/',
    title: 'Footer awake state with the rail collapsed',
    since: '#379',
    note: 'Collapsed, the rail foot keeps only its status light, a dot; keeping awake and the last sleep are in its tooltip either way.',
    init: () => localStorage.setItem('tracon-rail', 'narrow'),
    api: base({
      '/api/awake': awake({ held: true, reason: '2 sessions working', method: 'logind', error: null, last_suspend: { woke_ago: 300000, asleep_ms: 600000 } }),
    }),
    sizes: ['desktop'],
  },
  {
    id: 'home-connection-lost',
    area: 'home',
    route: '/',
    title: 'Banner: connection lost',
    note: 'Stream dropped after it opened; footer reads "offline".',
    init: stream({ fail: true }),
    act: lost,
    api: base(),
  },
  {
    id: 'home-node-refused',
    area: 'home',
    route: '/',
    title: 'Banner: node failed its isolation check, details open',
    note: 'Refused banner with the technical details expanded (check, what it saw, remedy). Long unbroken detail text.',
    api: base({
      '/api/nodes': [
        node({
          state: 'refused',
          failed_check: 'network_isolated',
          failed_detail:
            'harness container could reach http://169.254.169.254/latest/meta-data/ directly; expected the internal network tracon-boundary-net-9f31c6a870d24b5e to have no route except via the gateway',
        }),
        peer(),
      ],
    }),
    act: clickText('technical details'),
  },
  {
    id: 'home-node-cannot-run',
    area: 'home',
    route: '/',
    title: 'Banner: the serving node cannot run tasks',
    note: 'Its only harness reports another version than it pins: the banner names the gap and links to setup. The peer can still run, so the composer stays.',
    api: base({
      '/api/nodes': [node({ harness: { id: 'claude', pinned: '2.5.0', found: '2.3.1', mismatch: true } }), peer()],
    }),
  },
  {
    id: 'home-more',
    area: 'home',
    route: '/more',
    title: 'More: the destinations the mark has no petal for',
    note: 'Usage and Settings: the entries past the sixth, then Settings.',
    api: base(),
    sizes: ['phone'],
  },
  {
    id: 'home-mark-waiting',
    area: 'home',
    route: '/',
    title: 'Phone: the navigation mark, closed, with something waiting',
    note: 'No bottom bar: the round mark in the right thumb corner carries the amber dot while anything waits on you. The page ends clear of it.',
    since: '#1263',
    api: base(),
    sizes: ['phone'],
    full: false,
  },
  {
    id: 'home-mark-open',
    area: 'home',
    route: '/',
    title: 'Phone: the mark tapped open',
    note: 'A quick tap leaves the fan open: six petals in the operator\'s order on a 90° arc, then a dashed More. Home has the dot and the accent border (current). The scrim covers the page.',
    since: '#1263',
    api: base(),
    sizes: ['phone'],
    full: false,
    act: tapMark,
  },
  {
    id: 'home-mark-selected',
    area: 'home',
    route: '/',
    title: 'Phone: holding the mark and sliding toward a petal',
    note: 'Still held: the petal the thumb heads for (Sessions) grows and fills with the accent, its label too, and the mark\'s hand points at it.',
    since: '#1263',
    api: base(),
    sizes: ['phone'],
    full: false,
    act: holdToward(-60, -130),
  },
  {
    id: 'home-mark-left',
    area: 'home',
    route: '/',
    title: 'Phone: the mark on the left, open',
    note: 'Settings › General › Navigation › Mark side: Left mirrors the mark, the arc and the labels.',
    since: '#1263',
    api: base(),
    sizes: ['phone'],
    full: false,
    init: leftMark,
    act: tapMark,
  },
  {
    id: 'home-stale-version',
    area: 'home',
    route: '/',
    title: 'Banner: the node was upgraded under this page',
    note: 'Node reports 0.30.0 while the page is 0.29.0: the reload banner.',
    api: base({ '/api/nodes': [node({ application_version: '0.30.0' }), peer()] }),
  },
  {
    id: 'home-hub-down',
    area: 'home',
    route: '/',
    title: 'Banner: hub unavailable, peer work held',
    note: 'Hub unreachable: dim banner, footer "hub down 18m", the peer review moves to "Outside this node" with its reason; held chips dimmed.',
    api: base({ '/api/mesh': mesh({ state: 'unreachable', since_ms: -1080000 }, { last_error: 'connect: connection refused', queued: 3 }) }),
  },
  {
    id: 'home-hub-reconnected',
    area: 'home',
    route: '/',
    title: 'Banner: hub reconnected',
    note: 'The hub came back while the page was open: green banner with the queued count.',
    init: stream(),
    api: base({ '/api/mesh': mesh({ state: 'unreachable', since_ms: -600000 }, { queued: 3 }) }),
    act: emit([{ type: 'mesh', ...mesh({ state: 'connected' }, { queued: 3, delivered_since_reconnect: 3 }) }]),
  },
  {
    id: 'home-banners-stacked',
    area: 'home',
    route: '/',
    title: 'Every banner at once',
    note: 'Connection lost + refused + stale version + hub down stacked above the composer; especially on phone.',
    init: stream({ fail: true }),
    act: lost,
    api: base({
      '/api/nodes': [
        node({ state: 'refused', failed_check: 'runtime', failed_detail: 'podman: cannot connect to the Podman socket', application_version: '0.30.0' }),
        peer(),
      ],
      '/api/mesh': mesh({ state: 'unreachable', since_ms: -5400000 }),
    }),
  },

  // --- Lanes and cards ------------------------------------------------------
  {
    id: 'home-decisions-all-kinds',
    area: 'home',
    route: '/',
    title: 'Waiting on you: every card kind',
    note: 'Question (choices), question (free text), permission, brokered approval, egress request, review, narrative report, issue draft, memory batch. Every question, permission and issue card is one DecisionCard row: Open · Reject/Deny/Discard · Allow/Publish in fixed slots, so Allow sits at the same x down the lane, and other answers on a line under them.',
    api: base({
      '/api/queue': queue({
        waiting: [permission(), approval(), egress()],
        reviews: [
          review(),
          review({
            id: 'rev-2',
            node_id: SELF,
            channel: 'personal',
            session_id: 's-run',
            title: 'Investigation: why the nightly export doubles rows',
            kind: 'report',
            files: '[]',
            added: 0,
            removed: 0,
            checks_json: null,
            ai_verdict_json: null,
            review_session_id: null,
            created_ms: -600000,
          }),
        ],
        promotions: [promotion()],
        running: [S_RUN],
        ended: [S_PLAN, S_OLD],
      }),
      '/api/operator/questions': {
        questions: [
          question(),
          question({ id: 'q-2', choices_json: '[]', prompt: 'Which staging database should the migration dry-run against?', created_ms: -200000 }),
        ],
      },
      '/api/operator/issues': { issues: [issue()] },
    }),
  },
  {
    id: 'home-gated-approvals',
    area: 'home',
    route: '/',
    title: 'Waiting on you: gated tools titled in words',
    note: 'pr_merge, run_rerun, service_start and repo_setup_propose cards carry the titles mcp::summarize gives them, not their arguments as JSON.',
    api: base({
      '/api/queue': queue({
        waiting: [
          ['ap-merge', 'pr_merge', 'pr_merge op/orbit#212: squash at 3e1f0a2', { repo: 'op/orbit', number: 212, head_sha: '3e1f0a2c9b8d7e6f5a4b', method: 'squash', operation_id: 'op-1' }],
          ['ap-rerun', 'run_rerun', 'run_rerun op/orbit: failed jobs of run 11893472205', { repo: 'op/orbit', run_id: 11893472205 }],
          ['ap-service', 'service_start', 'service_start postgres', { name: 'postgres', wait_secs: 30 }],
          ['ap-propose', 'repo_setup_propose', 'repo_setup_propose /var/home/op/src/orbit: Tried the draft twice in a fresh container.', { repo: '/var/home/op/src/orbit', checks: ['cargo nextest run'], why: 'Tried the draft twice in a fresh container.' }],
        ].map(([id, tool, title, args], i) =>
          approval({
            id,
            title,
            raw_input: JSON.stringify({ tool, arguments: args, approval_id: id, lane: null }),
            created_ms: -60000 * (i + 1),
          }),
        ),
        running: [S_RUN],
        ended: [S_PLAN, S_OLD],
      }),
    }),
  },
  {
    id: 'home-agent-and-external-lanes',
    area: 'home',
    route: '/',
    title: 'With the agent / Outside this node',
    note: 'Off-decision lanes with their reasons: a review being revised, an expired request, one publishing, an uncertain issue publication with a failure, a peer-held request.',
    api: base({
      '/api/nodes': [node(), peer({ reachable: false, last_seen_ms: -1500000 })],
      '/api/queue': queue({
        waiting: [
          permission({ id: 'perm-exp', title: 'Bash: cargo build --release', raw_input: JSON.stringify({ command: 'cargo build --release' }), created_ms: -1500000, expires_ms: -300000 }),
          permission({ id: 'perm-peer', node_id: PEER, session_id: 's-plan', title: 'Edit: src/gateway.rs', kind: 'edit', raw_input: JSON.stringify({ path: 'src/gateway.rs' }), intent: { channel: 'work', phase: 'execute', branch: 'feat/queue-metrics', session_state: 'running' } }),
        ],
        reviews: [
          review({ id: 'rev-3', node_id: SELF, channel: 'personal', state: 'revising', title: 'Rate-limit the public API per token', verdict_reason: 'Add a test for the burst case', created_ms: -2400000 }),
          review({ id: 'rev-4', node_id: SELF, channel: 'personal', state: 'publishing', title: 'Drop the unused v0 health endpoint', created_ms: -480000 }),
          review({ id: 'rev-5', created_ms: -3600000 }),
        ],
        running: [S_RUN],
        ended: [S_PLAN, S_OLD],
      }),
      '/api/operator/issues': {
        issues: [
          issue({ id: 'iss-9', state: 'uncertain', publish_error: 'POST /repos/cosmicspork/tracon/issues: timed out after 30 s; the issue may exist', created_ms: -5400000 }),
          issue({ id: 'iss-10', state: 'publishing', title: 'pr_status shows a stale head after a force-push', body: 'After a force-push, pr_status reports the previous head SHA until the next poll.\n\nExpected: the new head as soon as the push lands.', attachments_json: '[]', created_ms: -60000 }),
        ],
      },
    }),
  },
  {
    id: 'home-permission-request-open',
    area: 'home',
    route: '/',
    title: 'Permission card with the full request open',
    note: 'Expanded "Full request" with a long multi-line command; the summary line above it shows the whole command, wrapped.',
    api: base({
      '/api/queue': queue({
        waiting: [
          permission({
            title: 'Bash: cargo nextest run',
            raw_input: JSON.stringify({
              command:
                'cargo nextest run --workspace --all-features --no-fail-fast -E "test(/rate_limit::/) | test(/governor::/)" -- --test-threads=4 2>&1 | tee /tmp/nextest-rate-limits-$(date +%s).log',
              cwd: '/work/orbit',
              timeout: 600000,
            }),
          }),
        ],
        running: [S_RUN],
      }),
    }),
    act: clickText('Full request'),
  },
  {
    id: 'home-permission-answer-error',
    area: 'home',
    route: '/',
    title: 'Allow refused by the node (409)',
    note: 'The node rejects the answer: the error is appended to the card summary line.',
    api: base({
      '/api/queue': queue({ waiting: [permission()], running: [S_RUN] }),
      'POST /api/permissions/*/answer': { status: 409, body: { error: { code: 409, message: 'this request was already answered on another device' } } },
      'POST /api/permissions/perm-1/answer': { status: 409, body: { error: { code: 409, message: 'this request was already answered on another device' } } },
    }),
    act: async (page) => {
      await page.locator('button', { hasText: /^Allow$/ }).first().click()
    },
  },
  {
    id: 'home-question-answer-error',
    area: 'home',
    route: '/',
    title: 'Operator question: answer failed',
    note: 'Typed a free-text answer, the node answered 500: error line under the card (uses --red, which is not defined).',
    api: base({
      '/api/queue': queue({ running: [S_RUN] }),
      '/api/operator/questions': {
        questions: [question({ choices_json: '[]', prompt: 'Which staging database should the migration dry-run against?\nThe two candidates are orbit-staging-eu and orbit-staging-us.' })],
      },
      'POST /api/operator/questions/*/answer': { status: 500, body: { error: { code: 500, message: 'the session that asked has ended' } } },
    }),
    act: async (page) => {
      await page.getByPlaceholder('Free-text answer').fill('orbit-staging-eu')
      await page.getByRole('button', { name: 'Answer' }).click()
    },
  },
  {
    id: 'home-peer-question',
    area: 'home',
    route: '/',
    title: 'Operator question asked on a peer',
    note: "An agent on work-pod asked it; it shows and is answered here as this node's own are. No \"Cancel question\": withdrawing it is the asking node's to do.",
    since: '#521',
    api: base({
      '/api/queue': queue({ running: [S_RUN, session({ id: 's-peer', node_id: PEER, branch: 'fix/export-dupes', state: 'waiting_on_you' })] }),
      '/api/operator/questions': {
        questions: [
          question({
            id: 'q-peer',
            session_id: 's-peer',
            node_id: PEER,
            prompt: 'The nightly export writes each row twice when a retry overlaps the run. Dedupe on the export id, or skip a retry while a run is open?',
            choices_json: JSON.stringify(['Dedupe on export id', 'Skip overlapping retries']),
          }),
        ],
      },
    }),
  },
  {
    id: 'home-peer-external-approvals',
    area: 'home',
    route: '/',
    title: "Approvals an external harness raised on a peer",
    note: "A harness work-pod's operator runs asked with no session. Each card matches a local one: Open, Reject, Allow, with no fields and no Request changes form (that is on its page, read from work-pod). The setup proposal is an admin action there (\"admin action on work-pod\"). The plugin call's Allow is shown disabled: work-pod takes it only once its preview has been read on the page, and its title says so.",
    since: '#587',
    api: base({
      '/api/queue': queue({
        waiting: [
          approval({
            id: 'ap-peer-comment',
            node_id: PEER,
            session_id: null,
            raw_input: JSON.stringify({
              tool: 'pr_comment',
              arguments: { repo: 'op/orbit', number: 214, body: 'The export now dedupes on the export id, so a retry that overlaps a run writes each row once. The overlap test is in the PR.' },
              approval_id: 'ap-peer-comment',
              lane: 'laptop',
            }),
            intent: { channel: 'work' },
          }),
          approval({
            id: 'ap-peer-setup',
            node_id: PEER,
            session_id: null,
            title: 'repo_setup_propose /srv/src/orbit: Tried the draft twice in a fresh container.',
            raw_input: JSON.stringify({
              tool: 'repo_setup_propose',
              arguments: { repo: '/srv/src/orbit', checks: ['cargo nextest run'], why: 'Tried the draft twice in a fresh container.' },
              approval_id: 'ap-peer-setup',
              lane: 'laptop',
            }),
            intent: { channel: 'work' },
            created_ms: -120000,
          }),
          approval({
            id: 'ap-peer-plugin',
            node_id: PEER,
            session_id: null,
            title: 'sql-review__run: SELECT count(*) FROM export_rows GROUP BY export_id',
            raw_input: JSON.stringify({
              tool: 'sql-review__run',
              arguments: { sql: 'SELECT count(*) FROM export_rows GROUP BY export_id' },
              approval_id: 'ap-peer-plugin',
              lane: 'laptop',
            }),
            intent: { channel: 'work' },
            created_ms: -180000,
          }),
        ],
        running: [S_RUN],
      }),
    }),
  },
  {
    id: 'home-peer-behind',
    area: 'home',
    route: '/',
    title: "A peer whose frames arrive late: its card may already be decided",
    note: "work-pod's last hello says its outbox holds 41 frames, the oldest 14 minutes old, while its presence stays up. Its approval is shown dim, not amber, with \"may be decided · 14m behind\" (the tooltip says why and that answering is still safe). It settles once work-pod's frames arrive.",
    since: '#1471',
    api: base({
      '/api/nodes': [node(), peer({ outbox: { depth: 41, oldest_age_ms: 881000, at_ms: -5000, behind: true } })],
      '/api/queue': queue({
        waiting: [
          approval({
            id: 'ap-peer-behind',
            node_id: PEER,
            session_id: null,
            title: 'issue_create on op/orbit: Export writes each row twice',
            raw_input: JSON.stringify({
              tool: 'issue_create',
              arguments: { repo: 'op/orbit', title: 'Export writes each row twice', body: 'Each row is written twice when a retry overlaps the run.' },
              approval_id: 'ap-peer-behind',
              lane: 'laptop',
            }),
            intent: { channel: 'work' },
          }),
        ],
        running: [S_RUN],
      }),
    }),
  },
  {
    id: 'home-peer-approval',
    area: 'home',
    route: '/',
    title: "A peer's approval: one line and Open, as this node's own",
    note: "work-pod raised a session-less issue_create with a long body. Its owner is known, so the card is a one-line summary with Open (the page is read from work-pod): no argument fields, no Full request. The second card's node is not known here: it waits outside this node, dim, with \"node unknown\" and no answers.",
    since: '#1470',
    api: base({
      '/api/queue': queue({
        waiting: [
          approval({
            id: 'ap-peer-issue',
            node_id: PEER,
            session_id: null,
            title: 'issue_create on op/orbit: Export writes each row twice',
            raw_input: JSON.stringify({
              tool: 'issue_create',
              arguments: {
                repo: 'op/orbit',
                title: 'Export writes each row twice',
                body: '## Expected behavior\n\nA retry that overlaps a running export writes each row once.\n\n## Actual behavior\n\nEach row is written twice.\n\n## Reproduction\n\n1. Start an export.\n2. Retry it while it runs.\n',
              },
              approval_id: 'ap-peer-issue',
              lane: 'laptop',
            }),
            intent: { channel: 'work' },
          }),
          approval({
            id: 'ap-gone-issue',
            node_id: 'e0f1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f',
            session_id: null,
            title: 'issue_comment on op/orbit#212',
            raw_input: JSON.stringify({
              tool: 'issue_comment',
              arguments: { repo: 'op/orbit', number: 212, body: 'Confirmed on the nightly run: the retry overlapped the export and every row was written twice.' },
              approval_id: 'ap-gone-issue',
              lane: 'laptop',
            }),
            intent: { channel: 'work' },
            created_ms: -120000,
          }),
        ],
        running: [S_RUN],
      }),
    }),
  },
  {
    id: 'home-issue-long',
    area: 'home',
    route: '/',
    title: 'Issue draft: a long body stays one row',
    note: 'A 63-line draft with two attachments is a single row: title, where it publishes, line and attachment counts, and Open / Discard / Publish. The body is read on its page.',
    api: base({
      '/api/queue': queue({ running: [S_RUN] }),
      '/api/operator/issues': { issues: [LONG_ISSUE] },
    }),
  },
  {
    id: 'issue-draft-page',
    area: 'issue-draft',
    route: `/issue-drafts/${LONG_ISSUE.id}`,
    title: 'Issue draft page: body, attachments, decide bar',
    note: 'The body renders as prose with a Source toggle; attachments and the exact outgoing body are folded; Publish, a reason and Discard at the foot.',
    api: base({
      '/api/operator/issues': { issues: [LONG_ISSUE] },
      [`/api/operator/issues/${LONG_ISSUE.id}`]: { issue: LONG_ISSUE },
    }),
  },
  {
    id: 'issue-draft-outgoing',
    area: 'issue-draft',
    route: `/issue-drafts/${LONG_ISSUE.id}`,
    title: 'Issue draft page: exact outgoing body open',
    note: 'The literal text publication sends, attachments as JSON and the marker last.',
    sizes: ['desktop'],
    api: base({
      '/api/operator/issues': { issues: [LONG_ISSUE] },
      [`/api/operator/issues/${LONG_ISSUE.id}`]: { issue: LONG_ISSUE },
    }),
    act: top(async (page) => {
      await page.getByText('Exact outgoing body').click()
    }),
  },
  {
    id: 'issue-draft-uncertain',
    area: 'issue-draft',
    route: '/issue-drafts/iss-9',
    title: 'Issue draft page: publication uncertain',
    note: 'The last publication timed out; the operator searches for the marker and retries, or discards.',
    api: base({
      [`/api/operator/issues/iss-9`]: {
        issue: issue({ id: 'iss-9', state: 'uncertain', publish_error: 'POST /repos/cosmicspork/tracon/issues: timed out after 30 s; the issue may exist' }),
      },
    }),
  },
  {
    id: 'issue-draft-published',
    area: 'issue-draft',
    route: '/issue-drafts/iss-11',
    title: 'Issue draft page: published',
    note: 'Decided: the facts show the published issue and nothing is left to do.',
    sizes: ['desktop'],
    api: base({
      [`/api/operator/issues/iss-11`]: {
        issue: issue({ id: 'iss-11', state: 'published', published_url: 'https://github.com/cosmicspork/tracon/issues/1501', published_number: 1501, approved_ms: -600000, decided_ms: -600000 }),
      },
    }),
  },
  {
    id: 'home-reviews-variants',
    area: 'home',
    route: '/',
    title: 'Review cards: verdicts, checks, claimed, GitLab',
    note: 'AI verdict "changes suggested", still reviewing, no checks, claimed, and an MR.',
    api: base({
      '/api/queue': queue({
        reviews: [
          review({ id: 'rev-a', node_id: SELF, channel: 'personal', ai_verdict_json: JSON.stringify({ verdict: 'request_changes', summary: 'Burst handling untested.', findings: [], model: 'opus', session_id: 's-review', at_ms: 0 }), title: 'Rate-limit the public API per token', created_ms: -3000000 }),
          review({ id: 'rev-b', node_id: SELF, channel: 'personal', ai_verdict_json: null, title: 'Bump axum to 0.9', files: JSON.stringify(['Cargo.toml', 'Cargo.lock']), added: 412, removed: 398, created_ms: -2000000 }),
          review({ id: 'rev-c', node_id: SELF, channel: 'personal', checks_json: null, ai_verdict_json: null, review_session_id: null, claimed_ms: -60000, state: 'claimed', title: 'Docs: explain the per-token limiter', files: JSON.stringify(['docs/limits.md']), added: 38, removed: 2, created_ms: -1000000 }),
          review({ id: 'rev-d', provider: 'gitlab', target: 'platform/orbit', title: 'Export queue metrics per channel', created_ms: -500000 }),
        ],
        running: [S_RUN],
      }),
    }),
  },
  {
    id: 'home-long-content',
    area: 'home',
    route: '/',
    title: 'Overflow: long titles, branches, repos, many rows',
    note: 'Long unbroken branch and repo names, a 160-char review title, a long permission title, 7 running sessions and 6 landed.',
    api: (() => {
      const running = Array.from({ length: 7 }, (_, i) =>
        session({
          id: `s-r${i}`,
          branch: i === 0 ? LONG_BRANCH : `feat/task-${i}-${'x'.repeat(i * 6)}`,
          repo_path: i % 2 ? LONG_REPO : '/home/op/src/orbit',
          state: ['running', 'running', 'waiting_on_check', 'paused', 'starting', 'suspended', 'waiting_on_you'][i],
          turn_active: i === 0 ? 1 : 0,
          tokens_used: 150000 * (i + 1),
          model: i === 3 ? 'anthropic/claude-opus-4-20250514-with-a-long-suffix' : 'sonnet',
          updated_ms: -60000 * (i + 1),
        }),
      )
      const ended = Array.from({ length: 6 }, (_, i) =>
        session({
          id: `s-e${i}`,
          branch: i === 0 ? `${LONG_BRANCH}-again` : `fix/landed-${i}`,
          repo_path: i === 1 ? LONG_REPO : '/home/op/src/orbit',
          state: 'closed',
          end_reason: 'phase_done',
          phase: i % 2 ? 'plan' : 'execute',
          created_ms: -86400000 - i * 3600000,
          updated_ms: -80000000 - i * 3600000,
          tokens_used: 1999000,
        }),
      )
      const q = queue({
        waiting: [
          permission({
            title: 'Bash: ./scripts/regenerate-fixtures-for-every-supported-database-engine-and-locale-combination.sh --all --verbose',
            raw_input: JSON.stringify({ command: './scripts/regenerate-fixtures-for-every-supported-database-engine-and-locale-combination.sh --all --verbose' }),
            intent: { channel: 'personal', phase: 'execute', branch: LONG_BRANCH, session_state: 'running' },
          }),
        ],
        reviews: [
          review({
            id: 'rev-long',
            node_id: SELF,
            channel: 'personal',
            title: 'Replace the per-IP token bucket with a per-credential sliding-window limiter, backfill the per-channel usage metrics, and document the migration path for v1 callers',
            files: JSON.stringify(Array.from({ length: 48 }, (_, i) => `src/f${i}.rs`)),
            added: 12840,
            removed: 9321,
          }),
        ],
        running,
        ended,
      })
      return base({ '/api/queue': q, '/api/sessions': sessionsOf(q) })
    })(),
  },
  {
    id: 'home-session-end-reasons',
    area: 'home',
    route: '/',
    title: 'Landed rows: every way a session ends',
    since: '#375',
    note: 'Ended · node restarted (#375), provider exhausted, continued, failed with a humanised error, killed on budget, external harness detached. Also a peer-owned running row whose owner went quiet.',
    api: (() => {
      const q = queue({
        running: [
          session({ id: 's-peer', node_id: PEER, channel: 'work', branch: 'feat/queue-metrics', state: 'running', turn_active: 1, updated_ms: -1500000 }),
          session({ id: 's-ext', harness_id: 'external', harness_version: '', harness_agent: 'claude-code', harness_session_id: '2f0c9a1e-77b4-4d0a-9a51-0c3c0f6b7e21', repo_path: '', branch: 'repo-orbit', state: 'running', tokens_used: 0, budget_tokens: 0 }),
        ],
        ended: [
          session({ id: 's-nr', branch: 'feat/rate-limits', state: 'closed', end_reason: 'node_restart', last_error: 'node restarted while the session was live', created_ms: -7200000, updated_ms: -3600000 }),
          session({ id: 's-px', branch: 'fix/flaky-retry', state: 'closed', end_reason: 'provider_exhausted', created_ms: -9000000, updated_ms: -7000000 }),
          session({ id: 's-ct', branch: 'feat/rate-limits', state: 'closed', end_reason: 'continued', created_ms: -12000000, updated_ms: -7200000 }),
          session({ id: 's-fl', branch: 'chore/bump-deps', state: 'failed', last_error: 'rpc: rpc error -32603: Internal error (Unknown tool mcp__tracon__pipeline_wait)', created_ms: -20000000, updated_ms: -19000000 }),
          session({ id: 's-kb', branch: 'feat/full-text-search', state: 'killed_budget', tokens_used: 2004000, created_ms: -30000000, updated_ms: -25000000 }),
          session({ id: 's-dt', harness_id: 'external', harness_version: '', harness_agent: 'codex', repo_path: '', branch: 'lane-docs', state: 'closed', end_reason: 'detached', tokens_used: 0, budget_tokens: 0, created_ms: -40000000, updated_ms: -36000000 }),
        ],
      })
      return base({ '/api/queue': q, '/api/sessions': sessionsOf(q), '/api/nodes': [node(), peer({ reachable: false, last_seen_ms: -1500000 })] })
    })(),
  },
  {
    id: 'home-notification-deliveries',
    area: 'home',
    route: '/',
    title: 'Notification delivery attempts, expanded',
    note: 'The deliveries <details> under the lanes, opened: device ids are cut to 8 characters.',
    api: base({
      '/api/operator/notifications': {
        notifications: [
          { notification_id: '7d3f0a2c-6c1e-4b8e-9a52-1f0e4c7b2d91', expires_ms: 3000000, attempts: [{ device_id: 'b81c2e4f-0d7a-4c51-8e3b-9f2a6d1c0e57', outcome: 'service accepted (201)' }, { device_id: `node:${PEER}`, outcome: 'peer acknowledged delivery request' }] },
          { notification_id: 'e19b7c40-2a5d-4f3e-b6c8-70d1a9e2f4b3', expires_ms: 2400000, attempts: [] },
          { notification_id: '0c4a9e7f-81b2-4d6c-a3f5-2e7b0d9c1f68', expires_ms: 1200000, attempts: [{ device_id: `node:${PEER}`, outcome: 'refused: mesh is disabled' }] },
        ],
        receipt: 'device push-service attempts and peer acknowledgements only; human receipt is unknown',
      },
    }),
    act: clickText('Notification delivery attempts'),
  },

  // --- Your own agents (external lanes) -------------------------------------
  {
    id: 'home-external-agents',
    area: 'home',
    route: '/',
    title: 'Your own agents: lanes and a stopped channel',
    note: 'Running, exited and unknown-liveness lanes, one with requests waiting, an unlabelled lane, and the stopped-broker banner.',
    api: base({
      '/api/external': {
        enabled: true,
        channels: ['personal', 'work'],
        lanes: [
          { channel: 'personal', lane: 'tracon-spa-audit', last_ms: -40000, calls: 128, pending: 2, running: 1 },
          { channel: 'personal', lane: 'orbit-rate-limits', last_ms: -1800000, calls: 1, pending: 0, running: 0 },
          { channel: 'personal', lane: null, last_ms: -7200000, calls: 14, pending: 0, running: null },
        ],
        stopped: ['work'],
      },
    }),
  },
  {
    id: 'home-external-lane-log',
    area: 'home',
    route: '/',
    title: 'Your own agents: lane log open, pipeline followed',
    since: '#393',
    note: 'An expanded lane log with a followed pipeline: "following", job results, pipeline failed; plus approvals and a review submitted.',
    api: base({
      '/api/external': {
        enabled: true,
        channels: ['personal'],
        lanes: [{ channel: 'personal', lane: 'orbit-rate-limits', last_ms: -30000, calls: 23, pending: 1, running: 1 }],
        stopped: [],
      },
      '/api/external/personal/events': {
        events: [
          { seq: 1, channel: 'personal', node_id: SELF, lane: 'orbit-rate-limits', kind: 'tool_call', ref_id: null, payload: { title: 'submit_review' }, at_ms: -1500000 },
          { seq: 2, channel: 'personal', node_id: SELF, lane: 'orbit-rate-limits', kind: 'tool_result', ref_id: null, payload: { title: 'submit_review', status: 'approved' }, at_ms: -900000 },
          { seq: 3, channel: 'personal', node_id: SELF, lane: 'orbit-rate-limits', kind: 'pipeline_follow', ref_id: 'pf-1', payload: { project: 'op/orbit', pipeline_id: 18342, url: 'https://github.com/op/orbit/actions/runs/18342', started_by: 'run_rerun', changes: ['following'] }, at_ms: -600000 },
          { seq: 4, channel: 'personal', node_id: SELF, lane: 'orbit-rate-limits', kind: 'pipeline_follow', ref_id: 'pf-1', payload: { project: 'op/orbit', pipeline_id: 18342, url: 'https://github.com/op/orbit/actions/runs/18342', status: 'running', changes: ['`lint` passed', '`unit` passed'] }, at_ms: -400000 },
          { seq: 5, channel: 'personal', node_id: SELF, lane: 'orbit-rate-limits', kind: 'pipeline_follow', ref_id: 'pf-1', payload: { project: 'op/orbit', pipeline_id: 18342, url: 'https://github.com/op/orbit/actions/runs/18342', status: 'failed', changes: ['`e2e (chromium)` failed', '`e2e (webkit)` canceled', 'pipeline failed'] }, at_ms: -200000 },
          { seq: 6, channel: 'personal', node_id: SELF, lane: 'orbit-rate-limits', kind: 'approval_requested', ref_id: 'ap-7c21', payload: { title: 'pr_comment on op/orbit#212' }, at_ms: -60000 },
          { seq: 7, channel: 'personal', node_id: SELF, lane: 'orbit-rate-limits', kind: 'work_closed', ref_id: null, payload: { title: 'Rate-limit the public API per token', state: 'closed' }, at_ms: -30000 },
        ],
      },
    }),
    act: clickText('orbit-rate-limits'),
  },

  // --- Remote agents (through a [remote] gateway) ---------------------------
  {
    id: 'home-remote-agents',
    area: 'home',
    route: '/',
    title: 'Remote agents: two gateways, one waiting on you',
    since: '#1543',
    note: 'Remote lanes grouped by gateway with the subject each token named, one with a request waiting, and a Stop per channel they called on.',
    api: base({
      '/api/remote': {
        enabled: true,
        listen: '127.0.0.1:7427',
        gateways: [
          { name: 'homelab', issuer: 'agentgateway-homelab', audience: 'tracon-remote', channels: ['personal'], subjects: [], max_ttl_secs: 300, doors: [{ channel: 'personal', url: 'http://127.0.0.1:7427/mcp/remote/personal' }] },
          { name: 'office', issuer: 'agentgateway-office', audience: 'tracon-remote', channels: ['work'], subjects: [], max_ttl_secs: 300, doors: [{ channel: 'work', url: 'http://127.0.0.1:7427/mcp/remote/work' }] },
        ],
        lanes: [
          { channel: 'personal', lane: 'remote:homelab/ana@example.com', gateway: 'homelab', subject: 'ana@example.com', last_ms: -60000, calls: 42, pending: 1 },
          { channel: 'personal', lane: 'remote:homelab/research-bot', gateway: 'homelab', subject: 'research-bot', last_ms: -3600000, calls: 7, pending: 0 },
          { channel: 'work', lane: 'remote:office/0f3c9a1e-7b2d-4e5f-9a8b-1c2d3e4f5a6b', gateway: 'office', subject: '0f3c9a1e-7b2d-4e5f-9a8b-1c2d3e4f5a6b', last_ms: -7200000, calls: 3, pending: 0 },
        ],
        stopped: [],
      },
    }),
  },
  {
    id: 'home-remote-agents-stopped',
    area: 'home',
    route: '/',
    title: 'Remote agents: stopped on a channel',
    since: '#1543',
    note: 'Remote agents stopped on personal, with the Start that admits them again, and an expanded lane log.',
    api: base({
      '/api/remote': {
        enabled: true,
        listen: '127.0.0.1:7427',
        gateways: [{ name: 'homelab', issuer: 'agentgateway-homelab', audience: 'tracon-remote', channels: ['personal'], subjects: [], max_ttl_secs: 300, doors: [{ channel: 'personal', url: 'http://127.0.0.1:7427/mcp/remote/personal' }] }],
        lanes: [{ channel: 'personal', lane: 'remote:homelab/ana@example.com', gateway: 'homelab', subject: 'ana@example.com', last_ms: -60000, calls: 5, pending: 0 }],
        stopped: ['personal'],
      },
      '/api/external/personal/events': {
        events: [
          { seq: 1, channel: 'personal', node_id: SELF, lane: 'remote:homelab/ana@example.com', kind: 'tool_call', ref_id: null, payload: { title: 'doc_search "rate limits"' }, at_ms: -300000, caller: 'remote' },
          { seq: 2, channel: 'personal', node_id: SELF, lane: 'remote:homelab/ana@example.com', kind: 'tool_result', ref_id: null, payload: { title: 'doc_search "rate limits"', status: 'ok' }, at_ms: -299000, caller: 'remote' },
          { seq: 3, channel: 'personal', node_id: SELF, lane: 'remote:homelab/ana@example.com', kind: 'approval_requested', ref_id: 'ap-91', payload: { title: 'issue_create on op/orbit' }, at_ms: -120000, caller: 'remote' },
        ],
      },
    }),
    act: clickText('ana@example.com'),
  },

  // --- Readiness as a banner above the composer ------------------------------
  {
    id: 'home-readiness-ready',
    area: 'home',
    route: '/',
    title: 'Readiness: all three paths ready',
    since: '#387',
    note: 'A ready repository shows nothing: no banner, no line under the composer.',
    api: base(),
    act: async (page) => page.waitForTimeout(600),
  },
  {
    id: 'home-readiness-gaps',
    area: 'home',
    route: '/',
    title: 'Readiness: verify and publish lacking',
    since: '#387',
    note: 'A banner above the composer: no checks configured (verify) and a GitHub credential not bound (publish), each named once with where to close it; notes are not gaps and are left out.',
    api: base({
      '/api/readiness': readiness({
        verify: pathReady(
          'verify',
          [{ key: 'checks', message: 'no required checks; add `checks` to its [[repo]] entry' }],
          [{ key: 'image', message: "checks run in the harness image (ghcr.io/cosmicspork/tracon-harness:0.29.0)" }],
        ),
        publish: pathReady(
          'publish',
          [
            { key: 'checks', message: 'no required checks; add `checks` to its [[repo]] entry' },
            { key: 'credential', message: 'GitHub credential `gh`: not bound to channel personal on this node' },
          ],
        ),
      }),
    }),
    act: async (page) => page.locator('[data-testid=readiness]').waitFor(),
  },
  {
    id: 'home-readiness-not-a-repo',
    area: 'home',
    route: '/',
    title: 'Readiness: nothing ready (the node cannot launch)',
    since: '#387',
    note: 'A crit banner: the node refuses to launch anything, a long reason that must wrap; no link for gaps fixed on the node itself.',
    api: base({
      '/api/repos/recent': { repos: [], managed: [{ repo_path: LONG_REPO, full_name: 'acme-corporation/monorepo-with-a-very-long-name', host: 'gitlab.acme-corporation.example' }] },
      '/api/readiness': (req) => {
        const gap = { key: 'launch', message: 'this node is degraded: the gateway container is not running, so no session can reach a model until `tracon node restart` brings it back' }
        return {
          channel: req.query.channel,
          repo: req.query.repo,
          investigate: pathReady('investigate', [gap]),
          verify: pathReady('verify', [gap, { key: 'checks', message: 'no required checks; add `checks` to its [[repo]] entry' }]),
          publish: pathReady('publish', [gap, { key: 'remote', message: 'no `origin` remote' }]),
        }
      },
      '/api/queue': queue({ ended: [session({ id: 's-gone', repo_path: LONG_REPO, branch: 'feat/old', state: 'closed', end_reason: 'item_close', created_ms: -100000, updated_ms: -50000 })] }),
      '/api/sessions': [session({ id: 's-gone', repo_path: LONG_REPO, branch: 'feat/old', state: 'closed', end_reason: 'item_close', created_ms: -100000, updated_ms: -50000 })],
    }),
    act: async (page) => page.locator('[data-testid=readiness]').waitFor(),
  },
  {
    id: 'home-composer-model-open',
    area: 'home',
    route: '/',
    title: 'Composer: the model popover',
    note: '"automatic" names what it resolves to and the channel\'s binding; recent models marked; harness chips only when the model leaves a choice.',
    api: base(),
    act: async (page) => {
      await page.locator('.cmp [data-seg="model"]').click()
    },
  },
  {
    id: 'home-composer-repo-open',
    area: 'home',
    route: '/',
    title: 'Composer: the repository popover',
    note: 'Search, recent clones on this node, then the forge; upload is a link in the footer, a partial listing a dim note.',
    api: base(),
    act: async (page) => {
      await page.locator('.cmp [data-seg="repo"]').click()
    },
  },
  {
    id: 'home-preparation-incompatible',
    area: 'home',
    route: '/',
    title: 'Composer: preparation would refuse the devcontainer',
    since: '#388',
    note: 'The repository popover: the preparation line, each incompatibility with where its work belongs. Start is disabled, described by the preparation banner.',
    api: base({ '/api/preparation': PREP_BLOCKED }),
    act: async (page) => {
      await page.locator('.cmp [data-seg="repo"]').click()
      await page.locator('.prep details').first().waitFor()
      await page.$$eval('.prep details', (els) => els.forEach((e) => (e.open = true)))
    },
  },
  {
    id: 'home-preparation-blocked-closed',
    area: 'home',
    route: '/',
    title: 'Composer: preparation would refuse, no popover open',
    note: 'The first thing that would stop preparation is a red line at the top of the box, with a link that opens the repository popover.',
    api: base({ '/api/preparation': PREP_BLOCKED }),
    act: async (page) => page.locator('.cbanner-wrap').waitFor(),
  },
  {
    id: 'home-composer-plan-first',
    area: 'home',
    route: '/',
    title: 'Composer: plan first',
    note: 'The mode popover with plan first chosen; the prompt asks what the plan should cover and the button reads "Plan it".',
    api: base(),
    act: async (page) => {
      await page.locator('.cmp [data-seg="mode"]').click()
      await page.locator('[data-pop="mode"] .opt').nth(1).click()
      await page.locator('.cmp [data-seg="mode"]').click()
    },
  },
  {
    id: 'home-composer-budget-open',
    area: 'home',
    route: '/',
    title: 'Composer: the budget popover',
    note: 'Chips and a custom amount; the popover ends at the segment\'s right edge.',
    api: base(),
    act: async (page) => {
      await page.locator('.cmp [data-seg="budget"]').click()
    },
  },
  {
    id: 'home-composer-keyboard',
    area: 'home',
    route: '/',
    title: 'Composer: keyboard focus on a segment',
    note: 'Alt+↓ from the prompt reaches the bar, → moves on; the focused segment shows a ring and its label.',
    api: base(),
    sizes: ['desktop'],
    act: async (page) => {
      await page.locator('.cmp textarea').focus()
      await page.keyboard.press('Alt+ArrowDown')
      await page.keyboard.press('ArrowRight')
    },
  },
  {
    id: 'home-start-error',
    area: 'home',
    route: '/',
    title: 'Composer: the node refused to start the session',
    note: 'Start pressed and the node answered 409 at its ceiling: the "could not start" banner inside the composer.',
    api: base({
      'POST /api/sessions': { status: 409, body: { error: { code: 409, message: 'channel personal is at its daily ceiling (4.0M tokens); new sessions are refused until 00:00 UTC' } } },
    }),
    act: async (page) => {
      await page.locator('textarea').first().fill('Add a burst test for the per-token limiter')
      await page.getByRole('button', { name: 'Start', exact: true }).click()
    },
  },

  // --- Login gate -------------------------------------------------------------
  {
    id: 'home-login',
    area: 'home',
    route: '/',
    title: 'Login gate',
    screen: 'login',
    note: 'Every snapshot answers 401: the operator token form replaces the shell.',
    api: {
      '/api/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      '/api/operator/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      // Asked before signing in, as the login form does: answered, not refused.
      '/api/admin/access': { authenticated: false, token_configured: true, local: false },
    },
  },
  {
    id: 'home-login-rejected',
    area: 'home',
    route: '/',
    title: 'Login gate, token not accepted',
    screen: 'login',
    note: 'A token typed and refused: the error line under the field.',
    api: {
      '/api/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      '/api/operator/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      // Asked before signing in, as the login form does: answered, not refused.
      '/api/admin/access': { authenticated: false, token_configured: true, local: false },
      'POST /api/login': { status: 401, body: { error: { code: 401, message: 'token not accepted' } } },
    },
    act: async (page) => {
      await page.getByLabel('Operator token').fill('trc1.9f31c6a870d24b5e.wrongwrongwrong')
      await page.getByRole('button', { name: 'Log in' }).click()
    },
  },
  {
    id: 'home-login-checking',
    area: 'home',
    route: '/',
    title: 'Login gate, checking the token',
    screen: 'login',
    note: 'The exchange in flight: button reads "Checking…", input disabled.',
    api: {
      '/api/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      '/api/operator/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      // Asked before signing in, as the login form does: answered, not refused.
      '/api/admin/access': { authenticated: false, token_configured: true, local: false },
      'POST /api/login': never,
    },
    act: async (page) => {
      await page.getByLabel('Operator token').fill('trc1.9f31c6a870d24b5e.0123456789abcdef')
      await page.getByRole('button', { name: 'Log in' }).click()
    },
  },

  {
    id: 'home-login-home-unreachable',
    area: 'home',
    route: '/',
    title: 'Login gate, home offered but unreachable',
    since: '#1463',
    screen: 'login',
    note: "Sign in at home is the one primary button and Log in drops to a plain one; the unreachable home is a dim icon banner, not a red line.",
    api: {
      '/api/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      '/api/operator/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      '/api/admin/access': { authenticated: false, token_configured: true, local: false, home_sign_in: 'https://home.example/auth/mesh/sign-in?next=x', home_reachable: false },
    },
  },
  {
    id: 'home-login-device',
    area: 'home',
    route: '/',
    title: 'Login gate, signing in from another browser',
    since: '#1463',
    screen: 'login',
    note: 'After "Sign in from another browser": the code to compare in the shared code box, the link, its QR and the address, waiting with Cancel.',
    api: {
      '/api/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      '/api/operator/*': { status: 401, body: { error: { code: 401, message: 'log in' } } },
      '/api/admin/access': { authenticated: false, token_configured: true, local: false },
      'POST /api/auth/device': {
        approval_id: APPROVAL,
        kind: 'sign-in',
        device_code: 'dc-0123456789abcdef',
        user_code: 'BCDF-GHJK',
        approve_url: `https://laptop.example/#approve=${APPROVAL}`,
        interval: 5,
        expires_in: 300,
        expires_ms: 300000,
      },
      'POST /api/auth/device/token': never,
    },
    act: async (page) => {
      await page.getByRole('button', { name: 'Sign in from another browser' }).click()
      await page.getByTestId('device-code').waitFor()
    },
  },

  // --- Confirm at home -----------------------------------------------------------
  // Opened by another node's window (`#home-confirm=1&target&op`): home asks for
  // a passkey here and hands the proof back to the window that opened it.
  {
    id: 'home-confirm',
    area: 'home',
    route: `/#home-confirm=1&target=${PEER}&op=${'5e'.repeat(32)}&action=POST+%2Fapi%2Fadmin%2Frestart&summary=Restart+work-pod+now%2C+ending+its+2+running+sessions`,
    title: 'Confirm at home: an admin action another node asked for',
    since: '#1298',
    note: "The sheet replaces the shell: the asking node's name, its account of the action, the route, and Confirm with passkey.",
    // Opened from that node's window: there is one to hand the proof to.
    init: () => Object.defineProperty(window, 'opener', { value: { postMessage() {} } }),
  },
  {
    id: 'home-confirm-no-opener',
    area: 'home',
    route: `/#home-confirm=1&target=${PEER}&op=${'5e'.repeat(32)}&action=POST+%2Fapi%2Fadmin%2Frestart`,
    title: 'Confirm at home, opened on its own',
    note: 'No window opened it: the sheet says so and Confirm is disabled.',
  },

  // --- Device approval ---------------------------------------------------------
  // Opened from another window's link (`#approve=<id>`): the sheet replaces the
  // shell until it is decided or closed.
  {
    id: 'home-device-approval-sign-in',
    area: 'home',
    route: `/#approve=${APPROVAL}`,
    title: 'Device approval: sign in another window',
    note: 'A pending sign-in from the desktop app, opened in a browser with a passkey: the warning, the code field, who asked and from where.',
    api: base({ [`/api/auth/device/approvals/${APPROVAL}`]: deviceApproval() }),
  },
  {
    id: 'home-device-approval-step-up',
    area: 'home',
    route: `/#approve=${APPROVAL}`,
    title: 'Device approval: confirm an admin action, one try left',
    note: 'A step-up for a session that was itself signed in by approval: the action, the delegated session, the tries-left line.',
    api: base({
      [`/api/auth/device/approvals/${APPROVAL}`]: deviceApproval({
        kind: 'step-up',
        action: 'policy.install',
        summary: 'Install policy bundle v19',
        requester_session: 'a1b2c3d4',
        requester_delegated_from: 'Firefox on phone',
        code_tries_left: 1,
      }),
    }),
    act: async (page) => page.getByLabel('Code from that window').fill('BCDF-GHJK'),
  },
  {
    id: 'home-device-approval-no-passkey',
    area: 'home',
    route: `/#approve=${APPROVAL}`,
    title: 'Device approval: no passkey enrolled',
    note: 'Approve stays disabled with the reason under the code: approve at the node, or enroll a passkey first.',
    api: base({ [`/api/auth/device/approvals/${APPROVAL}`]: deviceApproval({ passkeys: 0 }) }),
  },
  {
    id: 'home-device-approval-settled',
    area: 'home',
    route: `/#approve=${APPROVAL}`,
    title: 'Device approval: already approved',
    note: 'A link opened again after it was used: the done line and a Done button, no code field.',
    api: base({ [`/api/auth/device/approvals/${APPROVAL}`]: deviceApproval({ status: 'consumed' }) }),
  },
  {
    id: 'home-device-approval-loading',
    area: 'home',
    route: `/#approve=${APPROVAL}`,
    title: 'Device approval: loading',
    note: 'The detail placeholder (a head, three chips and a card) and "Loading the request" in the sheet.',
    api: base({ [`/api/auth/device/approvals/${APPROVAL}`]: never }),
  },
  {
    id: 'home-device-approval-missing',
    area: 'home',
    route: `/#approve=${APPROVAL}`,
    title: 'Device approval: unknown or expired link',
    note: 'The node no longer holds the request: its message in place of the sheet, and Close.',
    api: base({
      [`/api/auth/device/approvals/${APPROVAL}`]: { status: 404, body: { error: { code: 404, message: 'no such approval request; it may have expired' } } },
    }),
  },

  // --- Enroll -----------------------------------------------------------------
  {
    id: 'home-enroll-local',
    area: 'home',
    route: '/nodes/enroll',
    title: 'Enroll, on the serving node',
    note: 'Hub configured, reached over loopback: the three explanatory sections and the Mesh administration button.',
    api: base(),
  },
  {
    id: 'home-enroll-remote',
    area: 'home',
    route: '/nodes/enroll',
    title: 'Enroll, reached remotely',
    note: 'Not loopback: the extra note under the button.',
    api: base({ '/api/nodes': [node({ loopback: false }), peer()] }),
  },
  {
    id: 'home-enroll-no-hub',
    area: 'home',
    route: '/nodes/enroll',
    title: 'Enroll without a hub',
    note: 'No hub configured: the crit banner instead of the sections.',
    api: base({ '/api/mesh': mesh({ state: 'disabled' }, { hub_url: null, fingerprint: null, last_ok_ms: null }) }),
  },

  // --- Desktop setup (/setup.html) ------------------------------------------
  {
    id: 'home-setup-desktop-fresh',
    area: 'home',
    route: '/setup.html',
    title: 'Desktop setup, nothing installed (Linux)',
    note: 'No Podman, no service, no CLI: install link, disabled Install button (blocked by Podman).',
    init: tauri(setupStatus({ owner: 'none', node_version: null, cli_version: null, service_installed: false, service_running: false, podman: null })),
  },
  {
    id: 'home-setup-desktop-no-runtime',
    area: 'home',
    route: '/setup.html',
    title: 'Desktop setup, the node declares no runtime',
    note: 'The node that answers declares no `[runtime.<name>]` table: the runtime step is done in the node\'s own words, and nothing asks for Podman.',
    init: tauri(setupStatus({ podman: null, no_runtime: 'no runtime: this node runs no sandboxes' })),
  },
  {
    id: 'home-setup-desktop-macos-services',
    area: 'home',
    route: '/setup.html',
    title: "Desktop setup, macOS container services undetectable",
    note: 'Apple container found; whether its services run could not be told, with the CLI\'s error and `container system status` to try; the CLI is an older version.',
    init: tauri(
      setupStatus({
        platform: 'macos',
        owner: 'none',
        node_version: null,
        service_installed: false,
        service_running: false,
        podman: null,
        container: '/usr/local/bin/container',
        services: 'error',
        services_error: 'container system status: exit status 1: Error: failed to connect to the apiserver at /var/folders/7x/q1w2e3r4t5y6u7i8o9p0/T/com.apple.container.apiserver.sock: connection refused',
        cli_version: '0.27.2',
        cli_path: '/Users/op/.local/bin/tracon',
      }),
    ),
  },
  {
    id: 'home-setup-desktop-failing',
    area: 'home',
    route: '/setup.html',
    title: 'Desktop setup, service keeps exiting',
    note: 'Installed but crash-looping: its last words in a reason block, Restart and Reinstall buttons, PATH hint for the CLI.',
    init: tauri(
      setupStatus({
        owner: 'none',
        service_running: false,
        service_failing: true,
        service_error: 'Error: open /home/op/.local/state/tracon/node.db: database is locked (another tracon node is running with the same TRACON_STATE_DIR?)',
        path_hint: 'export PATH="$HOME/.local/bin:$PATH"',
      }),
    ),
  },
  {
    id: 'home-setup-desktop-ready',
    area: 'home',
    route: '/setup.html',
    title: 'Desktop setup, everything done',
    note: 'All steps checked, Restart node offered, Open tracon.',
    init: tauri(setupStatus()),
  },
  {
    id: 'home-setup-desktop-foreign',
    area: 'home',
    route: '/setup.html',
    title: 'Desktop setup, a node started outside the app',
    note: 'A foreign node answers: service step explains, no install button, Open tracon still offered.',
    init: tauri(setupStatus({ owner: 'foreign', service_installed: false, service_running: false })),
  },
  {
    id: 'home-setup-desktop-loading',
    area: 'home',
    route: '/setup.html',
    title: 'Desktop setup, looking at the machine',
    note: 'The status call has not answered yet.',
    init: tauri(null, { hang: true }),
    sizes: ['desktop'],
  },
  {
    id: 'home-setup-desktop-error',
    area: 'home',
    route: '/setup.html',
    title: 'Desktop setup, status command failed',
    note: 'The IPC call rejects: only the error line shows, with no steps and no way to retry but waiting.',
    init: tauri(null, { reject: 'desktop_setup_status: failed to read ~/.config/systemd/user/tracon.service: Permission denied (os error 13)' }),
  },

  // --- Settings cards the home links to -----------------------------------
  {
    id: 'home-push-devices',
    area: 'home',
    route: '/settings#device',
    title: 'This device and registered devices',
    note: 'Push toggle, and four registered devices: this browser, a local one, a failing phone, a long user agent.',
    api: settings({
      '/api/push/subscriptions': {
        devices: [
          { id: 'd-1', user_agent: 'Chrome 142 on Linux', created_ms: -86400000, last_ok_ms: -120000, fail_count: 0, local: true, mine: true },
          { id: 'd-2', user_agent: 'Safari on iPhone (Home Screen)', created_ms: -604800000, last_ok_ms: -3600000, fail_count: 0, local: false, mine: false },
          { id: 'd-3', user_agent: 'Firefox 145 on Android', created_ms: -1209600000, last_ok_ms: null, fail_count: 7, local: false, mine: false },
          { id: 'd-4', user_agent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36 Edg/142.0.0.0', created_ms: -2592000000, last_ok_ms: -2000000000, fail_count: 1, local: false, mine: false },
        ],
      },
    }),
  },
  {
    id: 'home-push-denied',
    area: 'home',
    route: '/settings#device',
    title: 'Push enrollment: notifications blocked',
    since: '#403',
    note: 'Turning push on where the site is blocked: the stage message in the crit colour.',
    init: () => {
      Notification.requestPermission = () => Promise.resolve('denied')
    },
    api: settings(),
    act: async (page) => {
      await page.getByText(/Push from .* to this device/).click()
      await page.waitForSelector('.note')
    },
  },
  {
    id: 'home-push-service-refused',
    area: 'home',
    route: '/settings#device',
    title: "Push enrollment: the browser's push service refused",
    since: '#403',
    note: 'Permission granted, the subscribe call rejected by the push service: the message names that stage and quotes the browser.',
    init: () => {
      Notification.requestPermission = () => Promise.resolve('granted')
      PushManager.prototype.getSubscription = () => Promise.resolve(null)
      PushManager.prototype.subscribe = () => Promise.reject(new DOMException('Registration failed - push service not available', 'AbortError'))
    },
    api: settings(),
    act: async (page) => {
      await page.getByText(/Push from .* to this device/).click()
      await page.waitForSelector('.note')
    },
  },
  {
    id: 'home-push-node-refused',
    area: 'home',
    route: '/settings#device',
    title: 'Push enrollment: the node did not record the device',
    since: '#403',
    note: 'Subscribed in the browser, then POST /api/push/subscriptions answered 500: "its storage failed: …".',
    init: () => {
      Notification.requestPermission = () => Promise.resolve('granted')
      const sub = {
        endpoint: 'https://fcm.googleapis.com/fcm/send/dXJ0aGVyZS1pcy1ub3RoaW5nLWhlcmU',
        toJSON: () => ({ endpoint: 'https://fcm.googleapis.com/fcm/send/dXJ0aGVyZS1pcy1ub3RoaW5nLWhlcmU', keys: { p256dh: 'BPx', auth: 'aa' } }),
        unsubscribe: () => Promise.resolve(true),
      }
      PushManager.prototype.getSubscription = () => Promise.resolve(null)
      PushManager.prototype.subscribe = () => Promise.resolve(sub)
    },
    api: settings({
      'POST /api/push/subscriptions': { status: 500, body: { error: { code: 500, message: 'database is locked' } } },
    }),
    act: async (page) => {
      await page.getByText(/Push from .* to this device/).click()
      await page.waitForSelector('.note')
    },
  },
]
