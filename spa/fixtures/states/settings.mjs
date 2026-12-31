// Settings (/settings and its #sections): every card in its populated, empty,
// error and editing states. The baseline api.json lacks most of what Settings
// reads (/api/config, /api/authority/grants, the admin routes, the manifest,
// the repository table, the data inventory) and its /api/mesh and /api/nodes
// rows are older shapes, so every state here starts from BASE below.

import CONFIG_FILE from '../config.json' with { type: 'json' }

const SELF = '9f31c6a870d24b5e8c1f0a6d3e7b2905a4c8d1e6f0b3a7c2d5e8f1a4b7c0d3e6'
const PEER = '4b8e2d90c1f6a35720e9d4b8a1c5f3e7d0b6a2c8e4f1d7b3a9c5e0f2d8b4a6c1'
const GONE = 'c27d90e1b4a6f3582d0c9e7b1a4f6d3c8e2b5a9f0d7c4e1b6a3f8d2c5e9b0a7d'

const MODELS = [
  { value: 'anthropic/sonnet', name: 'Claude Sonnet', harnesses: ['claude'] },
  { value: 'anthropic/opus', name: 'Claude Opus', harnesses: ['claude'] },
  { value: 'anthropic/haiku', name: 'Claude Haiku', harnesses: ['claude'] },
  { value: 'openrouter/qwen3-coder', name: 'Qwen3 Coder (OpenRouter)', harnesses: ['native'] },
  { value: 'openrouter/deepseek-v3', name: 'DeepSeek V3 (OpenRouter)', harnesses: ['native'] },
]

const P_ANTHROPIC = {
  name: 'anthropic',
  state: 'connected',
  kind: 'oauth',
  can_login: true,
  url: null,
  error: null,
  identity: 'operator@example.com',
  expires_ms: 5400000,
  channels: ['personal', 'work'],
  updated_ms: -3600000,
}
const P_CODEX = {
  name: 'openai-codex',
  state: 'pending',
  kind: null,
  can_login: true,
  url: 'https://auth.openai.com/codex/device',
  completion: 'device_code',
  completion_note: 'The code expires in 15 minutes.',
  device_code: 'WDJB-MJHT',
  error: null,
  identity: null,
  expires_ms: null,
  channels: ['personal'],
  updated_ms: -60000,
}
const P_OPENROUTER = {
  name: 'openrouter',
  state: 'connected',
  kind: 'api_key',
  can_login: false,
  url: null,
  error: null,
  identity: null,
  expires_ms: null,
  channels: ['personal'],
  declared: true,
  updated_ms: -86400000 * 3,
}
const P_OPENAI_FAILED = {
  name: 'openai',
  state: 'failed',
  kind: 'api_key',
  can_login: false,
  url: null,
  error: 'upstream refused the key: 401 invalid_api_key',
  identity: null,
  expires_ms: null,
  channels: ['work'],
  declared: true,
  updated_ms: -7200000,
}
const P_OPENAI_UNKEYED = {
  name: 'openai',
  state: 'disconnected',
  kind: null,
  can_login: false,
  declared: true,
  url: null,
  error: null,
  identity: null,
  expires_ms: null,
  channels: [],
  updated_ms: null,
}
const PROVIDERS = [P_ANTHROPIC, P_CODEX, P_OPENROUTER, P_OPENAI_FAILED]

const HARNESSES = [
  { id: 'claude', pinned: '2.5.0', found: '2.5.0', mismatch: false, default: true, image: 'localhost/tracon-claude:2.5.0', image_state: 'current' },
  { id: 'native', pinned: '0.35.0', found: '0.35.0', mismatch: false, default: false, image: 'localhost/tracon-harness-native', image_state: 'stale' },
]

// What each node's sandboxes give a session, as a current build says.
const PODMAN = { runtime: 'podman', tier: 'container', default: true, cpu: 4, memory_bytes: 8 * 2 ** 30, disk_bytes: 40 * 2 ** 30, max_sessions: 3, ready: true, not_ready: null, limits: true }

// Every runtime the serving node's build carries, as its own row lists them.
const KNOWN_RUNTIMES = [
  { runtime: 'podman', title: 'podman', about: "Rootless Podman on the node's own machine: each sandbox a container.", tier: 'container' },
  { runtime: 'apple', title: 'Apple container', about: "Apple's container CLI on the node's Mac: each sandbox a lightweight VM of its own.", tier: 'microvm' },
  { runtime: 'kubernetes', title: 'Kubernetes pod', about: "The node's cluster: each sandbox a pod of its own, with no privileges.", tier: 'container' },
]

const selfNode = (over = {}) => ({
  id: SELF,
  name: 'laptop',
  state: 'ready',
  failed_check: null,
  failed_detail: null,
  harness: { id: 'claude', pinned: '2.5.0', found: '2.5.0', mismatch: false },
  harnesses: HARNESSES,
  models: MODELS,
  checked_at_ms: -420000,
  is_self: true,
  reachable: true,
  last_seen_ms: null,
  providers: PROVIDERS,
  loopback: true,
  default_channel: 'personal',
  application_version: '0.29.0',
  runtimes: [PODMAN],
  known_runtimes: KNOWN_RUNTIMES,
  ...over,
})
const peerNode = (over = {}) => ({
  id: PEER,
  name: 'work-pod',
  state: 'ready',
  failed_check: null,
  failed_detail: null,
  harness: { id: 'claude', pinned: '2.5.0', found: '2.5.0', mismatch: false },
  models: MODELS.slice(0, 2),
  checked_at_ms: -60000,
  is_self: false,
  reachable: true,
  last_seen_ms: -22000,
  providers: [{ ...P_ANTHROPIC, channels: ['work'], expires_ms: 4100000 }],
  application_version: '0.29.0',
  runtimes: [PODMAN],
  ...over,
})
const goneNode = (over = {}) => ({
  ...peerNode(),
  id: GONE,
  name: 'build-box',
  reachable: false,
  last_seen_ms: -86400000 * 2,
  application_version: '0.27.1',
  providers: [],
  // An older build: it never said what its runtimes give a session.
  runtimes: undefined,
  ...over,
})
const NODES = [selfNode(), peerNode(), goneNode()]

const MESH = {
  hub: { state: 'connected' },
  hub_url: 'https://hub.example.net',
  node_id: SELF,
  fingerprint: 'SHA256:q3x9Lw0b8Yk2mH7tR1cV5nP4sJ6dA0fE',
  last_ok_ms: -12000,
  queued: 0,
  delivered_since_reconnect: 184,
  undecryptable: 0,
  held: 0,
  last_error: null,
  last_refusal: null,
}
const MESH_OFF = { ...MESH, hub: { state: 'disabled' }, hub_url: null, fingerprint: null, last_ok_ms: null, delivered_since_reconnect: 0 }

const ceiling = (usage, cap, state, unmetered = 0) => ({ usage_today: usage, ceiling: cap, state, unmetered_turns: unmetered })
const CHANNELS = [
  {
    name: 'personal',
    nodes: [SELF, PEER],
    bindings: {
      phases: { plan: { model: 'anthropic/opus' }, execute: { model: 'anthropic/sonnet' } },
      exhaustion: { policy: 'fallback_then_wait', fallback: 'openrouter/qwen3-coder' },
    },
    ceiling: ceiling(412000, 4000000, 'under'),
    archived: null,
  },
  {
    name: 'work',
    nodes: [SELF, PEER, GONE],
    bindings: { phases: { plan: { model: 'anthropic/opus' } }, notify: { enabled: false } },
    ceiling: ceiling(1660000, 2000000, 'near', 3),
    archived: null,
  },
  {
    name: 'client-hdr',
    nodes: [SELF],
    bindings: { phases: { execute: { model: 'anthropic/haiku-legacy' } }, exhaustion: { policy: 'fallback' } },
    ceiling: ceiling(1000000, 1000000, 'at'),
    archived: null,
  },
  {
    name: 'scratch',
    nodes: [SELF],
    bindings: {},
    ceiling: ceiling(0, null, 'none'),
    archived: -86400000 * 9,
  },
]

// A local model server, as the node lists it (node/src/local_server.rs).
const LLAMA = {
  upstream: 'http://127.0.0.1:9931',
  name: 'llama-cpp',
  models: [
    { id: 'qwen3-coder-30b', context: 65536 },
    { id: 'gpt-oss-20b', context: 32768 },
    { id: 'gemma-3-12b', context: null },
  ],
  embeddings: ['nomic-embed-text-v1.5'],
  needs_key: false,
  error: null,
  provider: null,
}
const LAN = 'http://192.168.1.20:9931'
const LOCAL_SERVER_ON = {
  '/api/labs': {
    flags: [{ id: 'local-server', title: 'Local server', description: 'Adds Local server to Add a provider.', added_in: '0.81.0', on: true }],
    scope: 'mesh',
    writable: true,
    refused: null,
  },
}
const openLocalServer = async (page) => {
  await click(page, 'Add a provider')
  await click(page, 'Local server')
  await page.getByText('Looking on').waitFor({ state: 'detached' })
}

const declared = (id, name, context, output, reasoning = true, attachment = false) => ({ id, name, context, output, reasoning, attachment })
const CONFIG = {
  node_name: 'laptop',
  harness: { id: 'claude', version: '2.5.0', tools: [] },
  session: { budget_tokens: 2000000, permission_timeout_secs: 900, approval_expiry_secs: 86400, default_channel: 'personal' },
  review: { max_diff_lines: 4000, max_files: 120 },
  gateway: { allow_hosts: [] },
  publish: { gh: '', glab: '', git: '' },
  external: { enabled: true },
  providers: {
    anthropic: {
      shape: 'anthropic',
      upstream: 'https://api.anthropic.com',
      credential: 'anthropic',
      login: 'claude',
      models: [declared('sonnet', 'Claude Sonnet', 200000, 64000), declared('opus', 'Claude Opus', 200000, 32000), declared('haiku', 'Claude Haiku', 200000, 8192, false)],
    },
    'openai-codex': { shape: 'openai', upstream: 'https://chatgpt.com/backend-api/codex', credential: 'openai-codex', login: 'codex', models: [] },
    openrouter: {
      shape: 'openai',
      upstream: 'https://openrouter.ai/api',
      credential: 'openrouter',
      login: null,
      models: [
        declared('qwen/qwen3-coder', 'Qwen3 Coder', 262144, 65536),
        declared('deepseek/deepseek-chat-v3', 'DeepSeek V3', 163840, 16384, false),
        declared('moonshotai/kimi-k2', 'Kimi K2', 131072, 16384),
        declared('z-ai/glm-4.6', 'GLM 4.6', 202752, 65536),
        declared('mistralai/devstral-medium', 'Devstral Medium', 131072, 32768, false, true),
      ],
    },
    openai: { shape: 'openai', upstream: 'https://api.openai.com/v1', credential: 'openai', login: null, models: [declared('gpt-5', 'GPT-5', 400000, 128000, true, true)] },
  },
  supervision: { timeout_secs: 900, dependency_inputs: [], max_snapshot_bytes: 52428800 },
  readonly: { hub_url: 'https://hub.example.net', runtime: 'podman', config_path: '/home/op/.config/tracon/node.toml' },
  running: { harness_id: 'claude', harness_version: '2.5.0', node_name: 'laptop' },
}
// The whole file beside the fields above (`GET /api/config`): the schema and
// the defaults from fixtures/config.json, this node's providers over them.
CONFIG.keys = CONFIG_FILE.keys
CONFIG.document = { ...CONFIG_FILE.document, providers: { openrouter: CONFIG.providers.openrouter, openai: CONFIG.providers.openai } }
CONFIG.effective = { ...CONFIG_FILE.effective, providers: CONFIG.providers }
CONFIG.toml = CONFIG_FILE.toml
CONFIG.hash = CONFIG_FILE.hash
CONFIG.running_hash = CONFIG_FILE.hash
CONFIG.redacted = CONFIG_FILE.redacted

// The same file after someone else changed it: what a reload after a 409 reads.
const MOVED = {
  ...CONFIG,
  hash: 'e1f0c2b7d9a84f36a5c1e0b2d4f6a8c0e2b4d6f8a0c2e4b6d8f0a2c4e6b8d0f2',
  document: { ...CONFIG.document, session: { ...CONFIG.document.session, budget_tokens: 1500000 } },
  effective: { ...CONFIG.effective, session: { ...CONFIG.effective.session, budget_tokens: 1500000 } },
}
// After a save, a read of node.toml asks for the moved file: per page, so
// every size and scheme of a state sees the same sequence.
const afterSave = `(() => {
  const real = window.fetch.bind(window)
  let saved = false
  window.fetch = (input, init = {}) => {
    const url = typeof input === 'string' ? input : input.url
    const method = (init.method || 'GET').toUpperCase()
    if (url === '/api/config' && method === 'PATCH') saved = true
    else if (url === '/api/config' && method === 'GET' && saved) return real('/api/config?moved=1', init)
    return real(input, init)
  }
})()`

const CREDENTIALS = {
  credentials: [
    { name: 'gh', kind: 'env', provider: null, channels: ['personal', 'work'], nodes: [PEER], identity: 'op-bot', expires_ms: null, env_keys: ['GH_TOKEN'] },
    { name: 'anthropic', kind: 'oauth', provider: 'anthropic', channels: ['personal', 'work'], nodes: [PEER], identity: 'operator@example.com', expires_ms: 5400000, env_keys: [] },
    { name: 'openrouter', kind: 'api_key', provider: 'openrouter', channels: ['personal'], nodes: [], identity: null, expires_ms: null, env_keys: ['API_KEY'] },
    { name: 'jira', kind: 'env', provider: null, channels: ['work'], nodes: [PEER], identity: null, expires_ms: null, env_keys: ['JIRA_URL', 'JIRA_EMAIL', 'JIRA_TOKEN'] },
    { name: 'sentry-readonly', kind: 'env', provider: null, channels: [], nodes: [], identity: null, expires_ms: null, env_keys: ['SENTRY_AUTH_TOKEN'] },
  ],
}

const rule = (id, verdict, reason, kinds, matches = []) => ({ id, verdict, reason, kinds, channels: [], matches, args: {} })
const RULES = [
  rule('read-anything', 'allow', 'Reading the workspace is the job.', ['read', 'glob', 'grep']),
  rule('edit-workspace', 'allow', 'Edits stay in the isolated worktree until reviewed.', ['edit', 'write']),
  rule('shell-ask', 'ask', 'A shell command can reach beyond the workspace.', ['bash']),
  rule('merge-ask', 'ask', 'Merging deploys on some repositories.', ['merge']),
  rule('force-push-deny', 'deny', 'History on a shared branch is never rewritten.', ['bash'], ['git push --force*', 'git push -f*']),
]
const GRANTS = [
  {
    id: 'g-1',
    action: 'merge',
    verdict: 'allow',
    target: 'github:op/orbit:pr:412',
    channel: 'personal',
    session_id: null,
    revision: '8d3f0a1c9e2b7d4f6a5c3e1b0d9f8a7c6e5d4b3a',
    expires_ms: 86400000,
    revoked_ms: null,
    reason: 'Release PR approved in chat; CI green on this head.',
    created_ms: -3600000,
  },
  {
    id: 'g-2',
    action: 'terminal',
    verdict: 'allow',
    target: 'terminal:s-run:/workspaces/s-run/orbit',
    channel: 'personal',
    session_id: 's-run',
    revision: null,
    expires_ms: null,
    revoked_ms: null,
    reason: 'Debug the flaky integration test interactively.',
    created_ms: -1800000,
  },
  {
    id: 'g-3',
    action: 'publish',
    verdict: 'deny',
    target: 'gitlab:platform/infrastructure/terraform-modules-shared-networking:mr:1187',
    channel: 'work',
    session_id: null,
    revision: null,
    expires_ms: null,
    revoked_ms: null,
    reason: 'Never publish to the shared networking modules from an agent session; changes there go through the platform team.',
    created_ms: -86400000 * 4,
  },
  {
    id: 'g-4',
    action: 'deploy',
    verdict: 'ask',
    target: 'gitlab:op/site:environment:staging',
    channel: 'work',
    session_id: null,
    revision: null,
    expires_ms: null,
    revoked_ms: -86400000,
    reason: 'Temporary staging access during the migration.',
    created_ms: -86400000 * 6,
  },
]
const AUTHORITY = { policy: { version: 12, rules: RULES, trusted: true }, grants: GRANTS }

const ACCESS = { authenticated: true, token_configured: true, local: true }

const compat = (over = {}) => ({
  runtime: 'compatible',
  pinned: '2.5.0',
  found: '2.5.0',
  harnesses: [
    { id: 'claude', default: true, runtime: 'compatible', pinned: '2.5.0', found: '2.5.0', image: null, image_state: 'current' },
    { id: 'native', default: false, runtime: 'compatible', pinned: '0.35.0', found: '0.35.0', image: null, image_state: 'stale' },
  ],
  checked_at_ms: -60000,
  models: { state: 'offered', offered: 5 },
  application: { state: 'compatible', local: '0.29.0', peer: '0.29.0' },
  wire: { state: 'compatible', local: 7, peer: 7 },
  policy: {
    identity: { state: 'compatible', local: 'ed25519:7Hq…c2Lw', peer: 'ed25519:7Hq…c2Lw' },
    bundle: { state: 'compatible', local: 'a1f9c04e77b2d3', peer: 'a1f9c04e77b2d3' },
    receipt: { state: 'supported', advertised: true, upgrade_needed: false },
  },
  ...over,
})
const ADMIN_MESH = {
  local: true,
  inventory_source: 'Membership as this node last read it from the hub directory, 40 s ago.',
  mesh: {},
  members: [
    {
      id: SELF,
      name: 'laptop',
      self: true,
      reachable: true,
      last_seen_ms: null,
      channels: ['@mesh', 'personal', 'work', 'client-hdr'],
      compatibility: compat({
        application: { state: 'local', local: '0.29.0', peer: null },
        wire: { state: 'local', local: 7, peer: null },
        policy: {
          identity: { state: 'local', local: 'ed25519:7Hq…c2Lw', peer: null },
          bundle: { state: 'local', local: 'a1f9c04e77b2d3', peer: null },
          receipt: { state: 'supported', advertised: true, upgrade_needed: false },
        },
      }),
    },
    { id: PEER, name: 'work-pod', self: false, reachable: true, last_seen_ms: -22000, channels: ['@mesh', 'personal', 'work'], compatibility: compat() },
    {
      id: GONE,
      name: 'build-box',
      self: false,
      reachable: false,
      last_seen_ms: -86400000 * 2,
      channels: ['@mesh', 'work'],
      compatibility: compat({
        runtime: 'mismatch',
        found: '2.3.1',
        harnesses: undefined,
        models: { state: 'unknown', offered: null },
        application: { state: 'mismatch', local: '0.29.0', peer: '0.27.1', upgrade_needed: true },
        wire: { state: 'mismatch', local: 7, peer: 6, upgrade_needed: true },
        policy: {
          identity: { state: 'compatible', local: 'ed25519:7Hq…c2Lw', peer: 'ed25519:7Hq…c2Lw' },
          bundle: { state: 'mismatch', local: 'a1f9c04e77b2d3', peer: '0be4d81c55a907' },
          receipt: { state: 'unknown_or_legacy', advertised: null, upgrade_needed: true },
        },
      }),
    },
  ],
  channels: [
    { name: 'personal', nodes: [SELF, PEER] },
    { name: 'work', nodes: [SELF, PEER, GONE] },
    { name: 'client-hdr', nodes: [SELF] },
  ],
  capabilities: {
    invite: true,
    remove_member: true,
    edit_member_channels: { available: false, reason: 'A member’s channels change by inviting it again with the channels it should hold; keys already handed over are not taken back.' },
  },
}
const bundle = (version, sha) => ({
  toml: `version = ${version}\n\n[[rule]]\nid = "read-anything"\nverdict = "allow"\nkinds = ["read", "glob", "grep"]\nreason = "Reading the workspace is the job."\n\n[[rule]]\nid = "shell-ask"\nverdict = "ask"\nkinds = ["bash"]\nreason = "A shell command can reach beyond the workspace."\n\n[[rule]]\nid = "force-push-deny"\nverdict = "deny"\nkinds = ["bash"]\nmatches = ["git push --force*", "git push -f*"]\nreason = "History on a shared branch is never rewritten."\n`,
  signature: 'MEUCIQDx3…',
  trust_identity: 'ed25519:7HqP4mZ0bN9xVv2Kc8sTq1yWf6eR3uLa5jDg0oIhc2Lw',
  bundle_sha256: sha,
  policy: { version, rules: RULES, trusted: true },
})
const POLICY = {
  installed: bundle(12, 'a1f9c04e77b2d3e8c5b6f0a9d2e1c4b7a8f3d6e9c0b5a2f1e4d7c8b9a6f3e0d1'),
  installed_error: null,
  running: { version: 12, rule_count: 5, trusted: true },
  trust_identity: 'ed25519:7HqP4mZ0bN9xVv2Kc8sTq1yWf6eR3uLa5jDg0oIhc2Lw',
  installation: { bundle_sha256: 'a1f9c04e77b2d3e8c5b6f0a9d2e1c4b7a8f3d6e9c0b5a2f1e4d7c8b9a6f3e0d1', source_node: SELF, rollout_id: 'ro-12', applied_ms: -86400000 * 2 },
  rollouts: [
    {
      id: 'ro-12',
      bundle_sha256: 'a1f9c04e77b2d3e8c5b6f0a9d2e1c4b7a8f3d6e9c0b5a2f1e4d7c8b9a6f3e0d1',
      policy_version: 12,
      source_node: SELF,
      created_ms: -86400000 * 2,
      updated_ms: -86400000 * 2 + 60000,
      targets: [
        { node_id: PEER, status: 'applied', confirmation: 'applied', compatibility: 'receipt_capable', detail: null, attempts: 1, last_sent_ms: -86400000 * 2, acknowledged_ms: -86400000 * 2 + 4000 },
        { node_id: GONE, status: 'offline', confirmation: 'unconfirmed', compatibility: 'unknown_or_legacy', detail: 'node has not been seen since the rollout was created; it is sent again when it returns', attempts: 3, last_sent_ms: -86400000, acknowledged_ms: null },
      ],
    },
    {
      id: 'ro-11',
      bundle_sha256: '0be4d81c55a9073f2e6d1c8b4a7f0e3d9c2b5a8f1e4d7c0b3a6f9e2d5c8b1a4f',
      policy_version: 11,
      source_node: SELF,
      created_ms: -86400000 * 12,
      updated_ms: -86400000 * 12,
      targets: [{ node_id: PEER, status: 'rejected', confirmation: 'rejected', compatibility: 'receipt_capable', detail: 'signature verified, but the trust identity differs from the one this node pinned', attempts: 1, last_sent_ms: -86400000 * 12, acknowledged_ms: -86400000 * 12 + 2000 }],
    },
  ],
  signing_key_present: true,
  key_holders: [
    { node_id: SELF, name: 'laptop', is_self: true },
    { node_id: PEER, name: 'work-pod', is_self: false },
  ],
  nodes: [
    { node_id: SELF, name: 'laptop', is_self: true, reachable: true, app_version: '0.29.0', bundle_sha256: 'a1f9c04e77b2d3e8c5b6f0a9d2e1c4b7a8f3d6e9c0b5a2f1e4d7c8b9a6f3e0d1', version: 12, standing: 'installed' },
    { node_id: PEER, name: 'work-pod', is_self: false, reachable: true, app_version: '0.29.0', bundle_sha256: 'a1f9c04e77b2d3e8c5b6f0a9d2e1c4b7a8f3d6e9c0b5a2f1e4d7c8b9a6f3e0d1', version: 12, standing: 'applied' },
  ],
}
/** v13 as a newer build ships it: one rule added, two tools added to
 *  brokered-reads, the shell rule unchanged. */
const SHIPPED_13 = bundle(12, '').toml
  .replace('version = 12', 'version = 13')
  .replace('kinds = ["read", "glob", "grep"]', 'kinds = ["read", "glob", "grep"]\n\n[[rule]]\nid = "brokered-reads"\nverdict = "allow"\nkinds = ["tool"]\nmatches = ["pr_status", "run_wait", "issue_list"]\nreason = "A read changes nothing."')
  .concat('\n[[rule]]\nid = "web-search"\nverdict = "allow"\nkinds = ["tool"]\nmatches = ["web_search"]\nreason = "A search reads; it counts toward the spend limit."\n')
const POLICY_12_WITH_READS = {
  ...POLICY,
  installed: {
    ...POLICY.installed,
    toml: bundle(12, '').toml.replace('kinds = ["read", "glob", "grep"]', 'kinds = ["read", "glob", "grep"]\n\n[[rule]]\nid = "brokered-reads"\nverdict = "allow"\nkinds = ["tool"]\nmatches = ["pr_status"]\nreason = "A read changes nothing."'),
  },
  shipped: { version: 13, toml: SHIPPED_13 },
}
const SHA_13 = 'b7c2e91f04d8a3c6e5f1b0d9a8c7e6f5d4c3b2a1f0e9d8c7b6a5f4e3d2c1b0a9'
/** v13 installed here a minute ago; work-pod still runs v12. */
const POLICY_13_BEHIND = {
  ...POLICY,
  installed: { ...bundle(13, SHA_13), toml: SHIPPED_13 },
  running: { version: 13, rule_count: 4, trusted: true },
  installation: { bundle_sha256: SHA_13, source_node: SELF, rollout_id: null, applied_ms: -60000 },
  shipped: { version: 13, toml: SHIPPED_13 },
  nodes: [
    { ...POLICY.nodes[0], bundle_sha256: SHA_13, version: 13 },
    { ...POLICY.nodes[1], standing: 'behind' },
  ],
}

const cap = (available, reason, recovery) => ({ available, reason, recovery })
const MAINTENANCE = {
  local: true,
  active_sessions: 2,
  service: {
    platform: 'linux',
    supervisor: 'systemd --user',
    container: 'podman 5.6.1 · rootless',
    unit_path: '/home/op/.config/systemd/user/tracon.service',
    unit_installed: true,
    state: { state: 'running', detail: 'active (running) since 3 h ago' },
    install: cap(true, 'The unit file can be written and the user manager reloaded.', 'Reinstalling rewrites the fixed unit; node.toml and state are untouched.'),
    uninstall: cap(true, 'The unit is installed by tracon and can be removed.', 'Run `tracon service install` to bring it back.'),
  },
  boundary: selfNode(),
  mesh: {},
}

const holding = (kind, label, unit, count, bytes, del, propagation) => ({ kind, label, unit, count, bytes, delete: del, propagation })
const RUNTIME = { path: '/settings#nodes', label: 'Nodes › Runtime storage, after archiving' }
const DATA = {
  database_bytes: 412_334_080,
  total_bytes: 6_948_120_576,
  holdings: [
    holding('sessions', 'Sessions', 'session', 1284, 38_221_504, null, 'Archiving ends a session and frees its workspace.'),
    holding('events', 'Session logs', 'event', 912_406, 301_884_416, null, 'Kept whole.'),
    holding('evidence', 'Candidates and evidence', 'candidate', 342, 41_009_152, null, 'Kept; a review may already be published.'),
    holding('documents', 'Stored documents', 'document', 63, 4_812_800, null, 'This node only, and read-only: the documents an older release wrote. `tracon doc export` writes them out as files, and `tracon gc --documents --apply` then removes them.'),
    holding('memories', 'Memories', 'memory', 1, 812, { path: '/memories', label: 'Memories, one at a time' }, "Deletes replicate to the channel's nodes and the hub, and leave recall."),
    holding('work', 'Work items', 'work item', 118, 902_144, { path: '/tasks', label: 'Tasks, one item at a time' }, "Deletes replicate to the channel's nodes and the hub. Sessions keep their record."),
    holding('index', 'Search index', 'vector', 24_610, 25_165_824, null, 'Rebuilt from memories. Not replicated.'),
    holding('workspaces', 'Workspaces', 'workspace', 37, 5_402_198_016, RUNTIME, 'This node only. Removing one ends resuming, exporting and restoring.'),
    holding('harness', 'Harness state', 'session', 211, 1_133_510_656, RUNTIME, 'This node only. Removing one ends resuming the session.'),
    holding('stash', 'Artefact stash', 'repository', 3, 412_090_368, null, 'This node only, for sessions alone. Each repository keeps up to 1 GB; past that the least recently used entries are evicted, and a session rebuilds what it misses.'),
  ],
}

const build = (over) => ({
  id: 'b-1',
  repo_path: '/var/lib/tracon/repos/github.com/op/orbit',
  kind: 'base',
  source_ref: 'main',
  source_commit: '3c9d0e1f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2d',
  image: 'localhost/tracon-repo-orbit@sha256:5e1c…',
  status: 'ready',
  log_tail: '',
  error: '',
  warnings: [],
  started_ms: -7200000,
  finished_ms: -7080000,
  ...over,
})
const REPO_ENV = {
  can_build: true,
  hash: 'f00dfeed',
  presets: [
    ['crates', ['crates.io', 'index.crates.io', 'static.crates.io']],
    ['npm', ['registry.npmjs.org']],
    ['pypi', ['pypi.org', 'files.pythonhosted.org']],
    ['packagist', ['packagist.org', 'repo.packagist.org', 'api.github.com', 'codeload.github.com']],
    ['github', ['github.com', 'api.github.com', 'codeload.github.com']],
  ],
  entries: [
    {
      entry: { path: 'github.com/op/orbit', dockerfile: '.devcontainer/Dockerfile', checks: ['cargo nextest run --workspace', 'bun run --cwd spa check'], timeout_secs: 1800, prepare: ['cargo fetch --locked', 'bun install --frozen-lockfile --cwd spa'], egress: ['crates', 'npm'], session_egress: true, commits: 'keep', style: { conventional: true, max_subject: 72 } },
      builds: [build({}), build({ id: 'b-2', kind: 'snapshot', image: 'localhost/tracon-snapshot-orbit-1a2b3c4d5e@sha256:9a0f…' })],
    },
    {
      entry: { path: '/home/op/src/ledger-etl', image: 'ghcr.io/op/python-toolchain@sha256:4f1a9c2e7b6d5e8a3c0f9b2d1e4a7c6b5d8e0f3a2c1b4d7e6f9a8c5b2e1d0f3a', prepare: ['uv sync --frozen'], egress: ['pypi'] },
      builds: [],
    },
  ],
}

// The repository screen reads its entries and their builds from
// `/api/repos/environments`; node.toml (`/api/config`) says the same table
// for the config editor.
const withRepos = (env) => ({
  '/api/repos/environments': env,
  '/api/config': { ...CONFIG, document: { ...CONFIG.document, repo: env.entries.map((item) => item.entry) } },
})

const MANIFEST = {
  channel: 'personal',
  items: [
    { channel: 'personal', kind: 'skill', name: 'release-notes', source: '/home/op/skills/release-notes', digest: '9f2c1a7e44b0', body: '', warnings: [], imported_ms: -86400000 * 3 },
    { channel: 'personal', kind: 'agent', name: 'reviewer', source: '/home/op/skills/agents/reviewer.md', digest: 'c40e88a1d2f3', body: '', warnings: ['names a tool the harness does not offer: WebFetch'], imported_ms: -86400000 },
    { channel: 'personal', kind: 'instruction', name: 'house-style', source: '', digest: '', body: 'Prefer small commits with conventional-commit subjects. Ask before adding a dependency. Run `just check` before submitting a review.', warnings: [], imported_ms: -3600000 },
  ],
  recorded: { channel: 'personal', revision: 6, digest: '4e1d0c9b8a7f6e5d', skills: [], instructions: [], agents: [], providers: [], policy_revision: 'v12' },
  next: {
    channel: 'personal',
    revision: 7,
    digest: '7b3a9f0e2c1d4e5f',
    skills: [{ name: 'release-notes', description: 'Draft release notes from merged PRs', source: '/home/op/skills/release-notes', digest: '9f2c1a7e44b0' }],
    instructions: [{ name: 'house-style', body: '…' }],
    agents: [{ name: 'reviewer', body: '…' }],
    providers: ['anthropic', 'openrouter'],
    policy_revision: 'v12',
  },
  error: null,
}

const TRANSFERS = {
  transfers: [
    { id: 't-1', candidate_id: 'cand-7f3e9a1c', channel: 'work', origin_node: PEER, target_node: SELF, created_ms: -5400000, files: 14, documents: 2, memories: 0, note: 'Continue the flaky-test fix on a machine with more cores.', import_state: null, session_id: null },
    { id: 't-2', candidate_id: 'cand-2b8d40e7', channel: 'personal', origin_node: GONE, target_node: null, created_ms: -86400000 * 3, files: 3, documents: 0, memories: 1, note: '', import_state: 'failed', session_id: null },
  ],
}

const PUSH_DEVICES = {
  devices: [
    { id: 'd-1', user_agent: 'Chrome 141 on Linux', created_ms: -86400000 * 20, last_ok_ms: -900000, fail_count: 0, local: true, mine: true },
    { id: 'd-2', user_agent: 'Safari on iPhone (installed web app)', created_ms: -86400000 * 40, last_ok_ms: -3600000 * 5, fail_count: 0, local: false, mine: false },
    { id: 'd-3', user_agent: 'Mozilla/5.0 (Linux; Android 15; Pixel 9 Pro Build/AP4A.250105.002; wv) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/141.0.7390.122 Mobile Safari/537.36', created_ms: -86400000 * 90, last_ok_ms: null, fail_count: 7, local: false, mine: false },
  ],
}

const EXTERNAL = { enabled: true, channels: ['personal', 'work', 'client-hdr'], lanes: [], stopped: [] }

// Two `[[mcp_server]]` entries: one listed, one the node cannot reach.
const MCP_SERVERS = {
  servers: [
    {
      name: 'linear',
      url: 'https://mcp.linear.app/mcp',
      channels: ['personal'],
      remote: true,
      credential: 'linear',
      listed: true,
      listed_secs_ago: 140,
      error: null,
      tools: [
        { name: 'linear__list_issues', remote: 'list_issues', description: 'List issues in a team.', setting: 'allow', decision: 'allow', rule_id: 'mcp_server.linear.allow' },
        { name: 'linear__create_issue', remote: 'create_issue', description: 'Create an issue.', setting: null, decision: 'ask', rule_id: null },
        { name: 'linear__delete_issue', remote: 'delete_issue', description: 'Delete an issue.', setting: 'deny', decision: 'deny', rule_id: 'mcp_server.linear.deny' },
      ],
    },
    {
      name: 'figma',
      url: 'http://127.0.0.1:3845/mcp',
      channels: ['personal', 'work'],
      credential: null,
      listed: false,
      listed_secs_ago: null,
      error: 'MCP server figma is unreachable: error sending request for url (http://127.0.0.1:3845/mcp)',
      tools: [],
    },
    // A server behind an access proxy: a header each for two credentials.
    // Its read-only marks are trusted, so two tools run because of one.
    {
      name: 'pages',
      url: 'https://pages.example.org/mcp',
      channels: ['personal'],
      credential: null,
      headers: { 'CF-Access-Client-Id': 'pages-id', 'CF-Access-Client-Secret': 'pages-secret' },
      trust_read_hints: true,
      listed: true,
      listed_secs_ago: 75,
      error: null,
      tools: [
        { name: 'pages__list', remote: 'list', description: 'List published pages.', setting: 'allow', decision: 'allow', rule_id: 'mcp_server.pages.allow' },
        { name: 'pages__show', remote: 'show', description: 'Show one page.', setting: null, decision: 'allow', rule_id: 'configured-server-reads', by_read_hint: true },
        { name: 'pages__doc_read', remote: 'doc_read', description: 'Read a document.', setting: null, decision: 'allow', rule_id: 'configured-server-reads', by_read_hint: true },
        { name: 'pages__publish', remote: 'publish', description: 'Publish a page.', setting: null, decision: 'ask', rule_id: null },
      ],
    },
    // A server the node starts itself, over stdio (#1507).
    {
      name: 'mail',
      url: '',
      command: '/home/linuxbrew/.linuxbrew/bin/himalaya',
      channels: ['personal'],
      credential: 'proton-bridge',
      listed: true,
      listed_secs_ago: 40,
      error: null,
      running: ['personal'],
      last_exit: 'idle for 900s',
      tools: [
        { name: 'mail__envelope_search', remote: 'envelope_search', description: 'Search envelopes.', setting: 'allow', decision: 'allow', rule_id: 'mcp_server.mail.allow' },
        { name: 'mail__message_compose', remote: 'message_compose', description: 'Compose a message.', setting: 'ask', decision: 'ask', rule_id: 'mcp_server.mail.ask' },
      ],
    },
  ],
}

// Settings › Plugins: one plugin with instances in three states and a
// previous build to roll back to, one with none, and one installed from a
// local archive (which only adding a new archive updates).
const INSTANCE = {
  plugin: 'sql-review',
  version: '0.3.1',
  digest: '5d1c0e8f2a7b9c3d4e6f8a0b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d',
  backoff_ms: null,
}
const PLUGINS = {
  plugins: [
    {
      name: 'sql-review',
      repo: 'example-org/sql-review',
      state: 'installed',
      active: { version: '0.3.1', tools: ['query', 'explain'] },
      previous: { version: '0.3.0', digest: '9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b' },
      pending: null,
      instances: [
        { ...INSTANCE, channel: 'personal', state: 'ready', pid: 48102, started_ms: Date.UTC(2026, 10, 18, 9, 12), uptime_secs: 1260, restarts: 0, last_error: null },
        { ...INSTANCE, channel: 'orbit', state: 'unhealthy', pid: null, started_ms: null, uptime_secs: null, restarts: 7, last_error: 'exited with code 1' },
        { ...INSTANCE, channel: 'research', state: 'backing_off', pid: null, started_ms: null, uptime_secs: null, restarts: 2, backoff_ms: 4000, last_error: 'not ready within 30s: initialize did not answer on its socket' },
      ],
    },
    {
      name: 'tickets',
      repo: 'example-org/tickets-plugin',
      state: 'installed',
      active: { version: '1.2.0', tools: ['search'] },
      previous: null,
      pending: null,
      instances: [],
    },
    {
      name: 'notes-index',
      repo: 'local:notes-index-0.1.0-x86_64-unknown-linux-musl.tar.gz',
      state: 'installed',
      active: { version: '0.1.0', tools: ['lookup'] },
      previous: null,
      pending: null,
      instances: [],
    },
  ],
}
const withPlugin = (name, over) => ({
  plugins: PLUGINS.plugins.map((p) => (p.name === name ? { ...p, ...over } : p)),
})

// Everything Settings reads, in its populated form.
const BASE = {
  '/api/nodes': NODES,
  '/api/node': selfNode(),
  '/api/mesh': MESH,
  '/api/channels': CHANNELS,
  '/api/providers': PROVIDERS,
  '/api/credentials': CREDENTIALS,
  '/api/authority/grants': AUTHORITY,
  '/api/admin/access': ACCESS,
  '/api/admin/mesh': ADMIN_MESH,
  '/api/admin/policy': POLICY,
  '/api/admin/maintenance': MAINTENANCE,
  '/api/maintenance/data': DATA,
  ...withRepos(REPO_ENV),
  '/api/manifest': MANIFEST,
  '/api/transfers': TRANSFERS,
  '/api/push/subscriptions': PUSH_DEVICES,
  '/api/external': EXTERNAL,
  '/api/mcp-servers': MCP_SERVERS,
  '/api/plugins': PLUGINS,
  // Where each plugin's data lives on the shown channel (#1303).
  '/api/channels/*/plugins': (req) => ({
    channel: decodeURIComponent(req.path.split('/')[3]),
    plugins: [
      { name: 'hours', title: 'Hours', installed: true, replica: true, owner: PEER, owner_since_ms: Date.now() - 86400000, copy: { sha256: 'ab'.repeat(32), version: '0.4.0', schema: 2, taken_ms: Date.now() - 20000, received_ms: Date.now() - 18000, from: PEER } },
      { name: 'hoja', title: 'Hoja', installed: true, replica: true, owner: null, owner_since_ms: null },
      { name: 'notes', title: 'Notes', installed: true, replica: true, owner: SELF, owner_since_ms: Date.now() - 3 * 86400000, sent: { sha256: 'cd'.repeat(32), taken_ms: Date.now() - 60000, pieces: 1 }, moving: { from: SELF, to: PEER, started_ms: Date.now() - 30000 } },
      { name: 'sql-review', title: 'SQL review', installed: true, replica: false, owner: null, owner_since_ms: null },
    ],
    holders: [SELF, PEER],
    self: SELF,
    can_set: true,
  }),
  '/api/plugins/sql-review/logs': {
    lines: [
      '[tracon] started 0.3.1 pid 48211',
      'sql-review 0.3.1 listening on /run/user/1000/tracon/p/3f9a01c2b7e4.sock',
      '[tracon] exited with code 1',
      '[tracon] started 0.3.1 pid 48230',
      'error: data directory: database is locked (another process holds reviews.db)',
      '[tracon] exited with code 1',
      '[tracon] unhealthy: not started again',
    ],
  },
  '/api/restart': {
    config: { boot_hash: CONFIG_FILE.hash, hash: CONFIG_FILE.hash, keys: [], unparseable: false },
    restart: { available: true, mechanism: 'systemd user service', reason: null },
    plan: null,
    busy: { turns: [], checks: 0, reviews: 0, plugins: [] },
    closing: [],
    last_error: null,
  },
}
// The switcher's peers (`?node=`): the reachable one answers its admin routes
// (`nodePath`) as this node does; build-box, unreachable, refuses each.
const unreachable = { status: 502, body: { error: { code: 502, message: 'build-box is not reachable: last seen 2 days ago' } } }
for (const route of ['channels', 'plugins', 'restart', 'authority/grants']) {
  BASE[`/api/nodes/${PEER}/admin/${route}`] = BASE[`/api/${route}`]
  BASE[`/api/nodes/${GONE}/admin/${route}`] = unreachable
}
BASE[`/api/nodes/${PEER}/config`] = { ...CONFIG, node: { id: PEER, name: 'work-pod', is_self: false } }
BASE[`/api/nodes/${GONE}/config`] = unreachable
const api = (over = {}) => ({ ...BASE, ...over })
const fail = (status, message) => ({ status, body: { error: { code: status, message } } })
const never = () => new Promise(() => {})

// A browser push stack the page can enrol against, without a real push
// service: permission, the worker's readiness, subscribe and the existing
// subscription are each set per state. A string, so it serialises as is.
const pushStub = ({ permission = 'granted', subscribed = false, subscribeError = null, noPush = false } = {}) => `(() => {
  const sub = {
    endpoint: 'https://fcm.googleapis.com/fcm/send/eXaMpLe-endpoint',
    toJSON() { return { endpoint: this.endpoint, keys: { p256dh: 'BExampleP256dhKey', auth: 'ExampleAuth' } } },
    unsubscribe: async () => { has = false; return true },
  }
  let has = ${subscribed}
  const reg = {
    pushManager: {
      getSubscription: async () => (has ? sub : null),
      subscribe: async () => {
        ${subscribeError ? `const e = new Error(${JSON.stringify(subscribeError[1])}); e.name = ${JSON.stringify(subscribeError[0])}; throw e` : 'has = true; return sub'}
      },
    },
  }
  const sw = {
    ready: Promise.resolve(reg),
    controller: null,
    register: async () => reg,
    getRegistration: async () => reg,
    addEventListener() {},
    removeEventListener() {},
  }
  Object.defineProperty(navigator, 'serviceWorker', { value: sw, configurable: true })
  ${noPush ? "delete window.PushManager; Object.defineProperty(window, 'PushManager', { value: undefined, configurable: true }); delete window.PushManager" : ''}
  if (window.Notification) {
    Object.defineProperty(Notification, 'permission', { get: () => ${JSON.stringify(permission === 'granted' ? 'default' : permission)}, configurable: true })
    Notification.requestPermission = async () => ${JSON.stringify(permission)}
  }
})()`

// The desktop shell's bridge, answering the commands Settings sends it.
const tauriStub = ({ platform = 'macos', update, setup, prefs }) => `(() => {
  const answers = ${JSON.stringify({
    desktop_update_status: update,
    desktop_setup_status: setup,
    desktop_preferences: prefs,
    desktop_managed_local: true,
  })}
  window.isTauri = true
  let cb = 0
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
    transformCallback: () => ++cb,
    unregisterCallback: () => {},
    convertFileSrc: (p) => p,
    invoke: async (cmd) => (cmd in answers ? answers[cmd] : null),
  }
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} }
  void ${JSON.stringify(platform)}
})()`
const SETUP = {
  platform: 'macos',
  owner: 'service',
  node_version: '0.29.0',
  sidecar_version: '0.29.0',
  cli_version: '0.28.0',
  cli_path: '/usr/local/bin/tracon',
  path_hint: null,
  service_installed: true,
  service_running: true,
  service_failing: false,
  service_error: null,
  podman: '5.6.1',
  machine: 'running',
  machine_error: null,
}

const CONNECTIONS_EMPTY = {
  '/api/nodes': [selfNode({ providers: [], models: [] })],
  '/api/providers': [
    { ...P_ANTHROPIC, state: 'disconnected', kind: null, identity: null, expires_ms: null, channels: [], updated_ms: null },
    { ...P_CODEX, state: 'disconnected', url: null, completion: null, completion_note: null, device_code: null, channels: [] },
  ],
  '/api/credentials': { credentials: [] },
  '/api/mcp-servers': { servers: [] },
  '/api/config': { ...CONFIG, providers: {} },
}

const click = (page, name, opts = {}) => page.getByRole('button', { name, exact: opts.exact ?? false }).first().click()
// In the tab's panel, not the section index beside it, which names the same cards.
const scrollTo = (page, text) => page.locator('.panel').getByText(text, { exact: false }).first().scrollIntoViewIfNeeded()
// A full-page shot taken while scrolled pins the sticky section nav and the
// rail mid-page; scroll back once the interaction is done.
const S = (id, route, title, rest = {}) => {
  const state = { id: `settings-${id}`, area: 'settings', route, title, api: api(rest.over), ...rest }
  delete state.over
  if (rest.act && rest.full !== false) {
    state.act = async (page, ctx) => {
      await rest.act(page, ctx)
      // Where the act left the page, so a page past the audit's height cap is
      // cut around it rather than at the top.
      await page.evaluate(() => {
        window.__auditFocus = window.scrollY
        window.scrollTo(0, 0)
      })
    }
  }
  return state
}

/** The Search card of a channel, its Labs flag on. */
const channelSearch = (over) => ({
  '/api/labs': {
    flags: [{ id: 'channel-embedding', title: 'Search model per channel', description: '', added_in: '0.81.0', on: true }],
    scope: 'mesh',
    writable: true,
    refused: null,
  },
  '/api/channels/*/embedding': {
    choice: 'local/bge-m3',
    model: 'local/bge-m3',
    sent_to: { host: '127.0.0.1', this_machine: true },
    indexed: 118,
    chunks: 240,
    error: null,
    node_model: null,
    providers: [
      { name: 'local', host: '127.0.0.1', this_machine: true, models: ['bge-m3'] },
      { name: 'openai', host: 'api.openai.com', this_machine: false, models: [] },
    ],
    ...over,
  },
})

const APP_LINKS_ON = { flags: [{ id: 'app-links', title: 'App links', description: '', added_in: '0.81.0', on: true }], scope: 'mesh', writable: true, refused: null }
/** This device's navigation for the baseline node, with one app link second. */
const withAppLink = () => {
  try {
    localStorage.setItem(
      'tracon-nav:9f31c6a870d24b5e8c1f0a6d3e7b2905a4c8d1e6f0b3a7c2d5e8f1a4b7c0d3e6',
      JSON.stringify([
        { kind: 'builtin', id: 'home' },
        { kind: 'link', name: 'Workboard', url: 'https://board.example.com/', icon: 'plan_update' },
      ]),
    )
  } catch {
    /* no storage: the default navigation */
  }
}

export default [
  // --- General ---------------------------------------------------------------
  S('general', '/settings#device', 'General: appearance and versions', {
    note: 'This device: the theme segmented control, the navigation list with its order and Shown boxes, push for this device off, and three registered devices. The per-node versions are on Everywhere now (settings-mesh).',
  }),
  S('general-app-links', '/settings#device', 'Navigation with an app link, and adding another', {
    note: 'With App links on in Labs: Workboard is a link, drawn in the rail with its own icon and opened in a new tab; the form takes a name, an https address and an icon, and refuses anything else.',
    since: '#1681',
    init: withAppLink,
    over: { '/api/labs': APP_LINKS_ON },
    act: async (page) => {
      await scrollTo(page, 'Add an app link')
      await page.getByRole('button', { name: 'Add an app link' }).click()
      await page.getByLabel('Name', { exact: true }).fill('Hours')
      await page.getByLabel('Address', { exact: true }).fill('http://hora.example.com')
      await page.getByRole('radio', { name: 'Clock' }).check()
      await page.getByRole('button', { name: 'Add link' }).click()
    },
  }),
  S('general-mark-side', '/settings#device', 'General on a phone: the mark side and the petals note', {
    note: 'Navigation gains "Mark side": Left / Right, shown only at phone width, kept per device. The note says the first six shown are petals.',
    since: '#1263',
    sizes: ['phone'],
    act: async (page) => {
      await scrollTo(page, 'Mark side')
    },
  }),
  S('general-desktop', '/settings#device', 'General in the desktop app', {
    note: 'Desktop-only cards: app preferences (macOS toggles), version and updates with an update ready and an older CLI to replace.',
    init: tauriStub({ update: { state: 'available', current_version: '0.28.0', available_version: '0.29.0' }, setup: SETUP, prefs: { open_window_at_launch: false, cmd_q_quits: true, hide_dock_when_closed: true } }),
    act: async (page) => {
      await scrollTo(page, 'Version & updates')
    },
  }),
  S('general-desktop-failing', '/settings#device', 'Desktop app: service keeps exiting, update failed', {
    note: 'Linux hides the ⌘Q and dock toggles; the service-failing reason and a long update failure message.',
    init: tauriStub({
      platform: 'linux',
      update: { state: 'failed', current_version: '0.29.0', message: 'signature verification failed for tracon_0.29.1_amd64.AppImage.tar.gz: the update manifest names a key this build does not trust (minisign key id 4F1A9C2E7B6D5E8A)' },
      setup: { ...SETUP, platform: 'linux', owner: 'none', node_version: null, service_running: false, service_failing: true, service_error: 'Error: bind 127.0.0.1:7420: address already in use (os error 98) — another process holds the node port' },
      prefs: { open_window_at_launch: true, cmd_q_quits: false, hide_dock_when_closed: false },
    }),
    act: async (page) => {
      await scrollTo(page, 'The node keeps exiting under the service')
    },
  }),

  S('nodes-peer-behind', '/settings#everywhere', 'Nodes: a peer whose outbox is behind', {
    note: "work-pod's last hello says 41 frames are queued, the oldest 14 minutes old: its row reads \"outbox 41 queued · oldest 14m\", and what is mirrored from it may be stale until they arrive.",
    since: '#1471',
    over: { '/api/nodes': [selfNode(), peerNode({ outbox: { depth: 41, oldest_age_ms: 881000, at_ms: -5000, behind: true } }), goneNode()] },
    act: async (page) => {
      await scrollTo(page, 'outbox 41 queued')
    },
    full: false,
  }),

  // --- Connections -----------------------------------------------------------
  S('connections', '/settings#nodes', 'Connections: providers, credentials, forge tokens', {
    note: 'One provider of each state: subscription connected (declared models open), device-code sign-in pending, API key connected (5 models, collapsed), API key failed. Node selector with an unavailable peer.',
  }),
  S('connections-sign-in-lists', '/settings#nodes', 'Connections: one provider signed in to two accounts, each with its own model list', {
    note: 'Anthropic signed in for personal and, with another account, for work: each sign-in lists its own models and has its own List again (#1523).',
    full: false,
    over: {
      '/api/providers': [
        {
          ...P_ANTHROPIC,
          sign_ins: [
            { credential: 'anthropic', state: 'connected', kind: 'oauth', identity: 'operator@example.com', expires_ms: 5400000, channels: ['personal'], bound: ['personal'] },
            { credential: 'anthropic@work', state: 'connected', kind: 'oauth', identity: 'operator@work.example', expires_ms: 7200000, channels: ['work'], bound: ['work'] },
          ],
        },
        P_OPENROUTER,
      ],
      '/api/node/catalogue': {
        providers: {
          anthropic: {
            discover: true,
            primary_sign_in: 'anthropic',
            catalogue: { models: [{ id: 'claude-sonnet-5', name: 'Claude Sonnet 5', context: 200000 }], fetched_ms: -600000 },
            merged: [],
            sign_ins: {
              anthropic: {
                channels: ['personal'],
                catalogue: { models: [{ id: 'claude-sonnet-5', name: 'Claude Sonnet 5', context: 200000 }], fetched_ms: -600000 },
                merged: [],
              },
              'anthropic@work': {
                channels: ['work'],
                catalogue: {
                  models: [
                    { id: 'claude-opus-5', name: 'Claude Opus 5', context: 200000, efforts: ['low', 'medium', 'high'], default_effort: 'medium' },
                    { id: 'claude-sonnet-5', name: 'Claude Sonnet 5', context: 200000 },
                  ],
                  fetched_ms: -600000,
                  error: 'upstream answered 503',
                  error_ms: -60000,
                },
                merged: [],
              },
            },
          },
        },
      },
    },
    act: async (page) => {
      await page.getByText('Listed by Anthropic for work', { exact: false }).first().scrollIntoViewIfNeeded()
    },
  }),
  S('connections-models-removed', '/settings#nodes', 'Connections: every declared model removed, unsaved', {
    note: 'The declared-models section stays open at 0 rows while the edit is unsaved, so Save models shows (#1423).',
    full: false,
    act: async (page) => {
      const section = page.locator('details.declared', { hasText: 'Declared models' }).first()
      for (let left = await section.locator('.mrow:not(.mhead)').count(); left > 0; left--) {
        await section.getByRole('button', { name: /^Remove / }).first().click()
      }
      await section.getByRole('button', { name: 'Save models' }).scrollIntoViewIfNeeded()
    },
  }),
  S('connections-empty', '/settings#nodes', 'Connections: nothing connected yet', {
    note: 'The crit "cannot run tasks" banner, and Providers empty: "No providers. Sessions need one." with Add a provider. Credentials and forge tokens are on Channels now (connections-empty-import).',
    over: CONNECTIONS_EMPTY,
  }),
  S('connections-empty-import', '/settings#channels', 'Connections: importing the first credential', {
    note: 'Import credential expanded on a node that holds none yet.',
    over: CONNECTIONS_EMPTY,
    act: async (page) => {
      await page.getByText('Import credential', { exact: true }).first().click()
      await scrollTo(page, 'Credential TOML')
    },
  }),
  S('connections-add-chooser', '/settings#nodes', 'Add a provider: chooser', {
    act: (page) => click(page, 'Add a provider'),
  }),
  S('connections-add-custom', '/settings#nodes', 'Add a provider: API key / custom form', {
    note: 'Custom provider form with a create error from the node.',
    over: { 'POST /api/credentials/import': fail(422, 'a credential named openrouter already exists; remove it first or choose another name') },
    act: async (page) => {
      await click(page, 'Add a provider')
      await click(page, 'API key / custom')
      await page.getByPlaceholder('openrouter', { exact: true }).fill('openrouter')
      await page.getByPlaceholder('https://openrouter.ai/api').fill('https://openrouter.ai/api/v1')
      await page.locator('input[type=password]').first().fill('sk-or-v1-0000')
      await click(page, 'Save provider')
    },
  }),
  // Local server, in Labs. (`local-server`)
  S('local-server-found', '/settings#nodes', 'Add a provider: a local server, found', {
    note: 'llama.cpp picked, with its models, name and channels; Ollama is already a provider.',
    over: {
      ...LOCAL_SERVER_ON,
      'POST /api/local-server/find': {
        pod: false,
        servers: [LLAMA, { ...LLAMA, upstream: 'http://127.0.0.1:11434', name: 'ollama-2', embeddings: [], provider: 'ollama' }],
      },
    },
    act: async (page) => {
      await openLocalServer(page)
      await page.locator('button.server').first().click()
      await scrollTo(page, 'Channels that may use it')
    },
  }),
  S('local-server-none', '/settings#nodes', 'Add a provider: no local server found', {
    over: { ...LOCAL_SERVER_ON, 'POST /api/local-server/find': { pod: false, servers: [] } },
    act: openLocalServer,
  }),
  S('local-server-pod', '/settings#nodes', 'Add a provider: a local server, on a node in a pod', {
    over: { ...LOCAL_SERVER_ON, 'POST /api/local-server/find': { pod: true, servers: [] } },
    act: openLocalServer,
  }),
  S('local-server-needs-key', '/settings#nodes', 'Add a provider: a local server that needs a key', {
    over: {
      ...LOCAL_SERVER_ON,
      'POST /api/local-server/find': {
        pod: false,
        servers: [{ ...LLAMA, models: [], embeddings: [], needs_key: true, error: 'the server answered 401: Invalid API Key' }],
      },
    },
    act: async (page) => {
      await openLocalServer(page)
      await page.locator('button.server').first().click()
    },
  }),
  S('local-server-check-failed', '/settings#nodes', 'Add a provider: a typed address that does not answer', {
    over: {
      ...LOCAL_SERVER_ON,
      'POST /api/local-server/find': { pod: false, servers: [] },
      'POST /api/local-server/check': {
        ...LLAMA,
        upstream: LAN,
        name: '',
        models: [],
        embeddings: [],
        error: 'no answer: Connection refused (os error 111)',
      },
    },
    act: async (page) => {
      await openLocalServer(page)
      await page.getByPlaceholder('http://192.168.1.20:9931').fill(LAN)
      await click(page, 'Check')
    },
  }),
  S('local-server-saved', '/settings#nodes', 'Add a provider: a local server saved, waiting for the restart', {
    over: {
      ...LOCAL_SERVER_ON,
      'POST /api/local-server/find': { pod: false, servers: [] },
      'POST /api/local-server/check': { ...LLAMA, upstream: LAN },
      'POST /api/credentials/import': { imported: ['llama-cpp'] },
      'POST /api/providers': { created: 'llama-cpp', restart_required: true },
    },
    act: async (page) => {
      await openLocalServer(page)
      await page.getByPlaceholder('http://192.168.1.20:9931').fill(LAN)
      await click(page, 'Check')
      await click(page, 'Save provider')
      await page.getByText('llama-cpp saved to node.toml').waitFor()
    },
  }),
  S('local-server-search', '/settings#nodes', 'Add a provider: a local server saved, offered for search', {
    note: 'Both Labs flags on. The server marks no embedding model, so one is picked, and the server says it does not embed.',
    over: {
      ...LOCAL_SERVER_ON,
      '/api/labs': {
        ...LOCAL_SERVER_ON['/api/labs'],
        flags: [
          ...LOCAL_SERVER_ON['/api/labs'].flags,
          { id: 'channel-embedding', title: 'Search model per channel', description: '', added_in: '0.81.0', on: true },
        ],
      },
      'POST /api/local-server/find': { pod: false, servers: [{ ...LLAMA, embeddings: [] }] },
      'POST /api/local-server/embeds': { error: 'the server answered 400: this model does not support embeddings' },
      'POST /api/credentials/import': { imported: ['llama-cpp'] },
      'POST /api/providers': { created: 'llama-cpp', restart_required: true },
    },
    act: async (page) => {
      await openLocalServer(page)
      await page.locator('button.server').first().click()
      await click(page, 'Save provider')
      await page.getByLabel('Embedding model').selectOption({ index: 1 })
      await page.locator('fieldset input[type=checkbox]').first().check()
      await click(page, 'Use for search')
      await page.getByText('did not embed').waitFor()
      await scrollTo(page, 'Channels to search with it')
    },
  }),
  S('connections-editing', '/settings#channels', 'Channels: replacing a token, confirming a share', {
    note: 'GitHub token editor (with the peer-copy warning), GitLab remove confirm is not reachable without a token, and a sealed-share confirmation.',
    act: async (page) => {
      await click(page, 'Replace')
      const sel = page.locator('.cred .ra select').first()
      await sel.selectOption({ index: 1 })
      await click(page, 'Review share')
    },
  }),
  S('nodes-provider-channels', '/settings#nodes', 'Nodes: editing the channels a sign-in serves', {
    note: 'A provider sign-in on this node, its channel editor open.',
    act: (page) => click(page, 'edit channels'),
  }),
  S('connections-unkeyed-default', '/settings#nodes', 'Connections: the built-in OpenAI API provider, never keyed', {
    note: 'openai is seeded into every node and has no key: it is left out rather than shown as a card nothing on the page can connect.',
    over: {
      '/api/providers': [P_ANTHROPIC, { ...P_OPENAI_UNKEYED, declared: false }],
    },
  }),
  S('connections-unkeyed-declared', '/settings#nodes', 'Connections: a declared API-key provider waiting for its key', {
    note: 'The operator named openai in node.toml and has not given it a key: the card says disconnected once and takes the key in place.',
    over: {
      '/api/providers': [P_ANTHROPIC, P_OPENAI_UNKEYED],
    },
  }),
  S('connections-unkeyed-refused', '/settings#nodes', 'Connections: a provider key the node refused', {
    note: 'The key field keeps what was typed and shows the node\'s refusal under it.',
    over: {
      '/api/providers': [P_ANTHROPIC, P_OPENAI_UNKEYED],
      'PUT /api/providers/openai/key': fail(409, 'openai holds a subscription sign-in; disconnect it before adding a key'),
    },
    act: async (page) => {
      await page.getByLabel('API key for OpenAI API').fill('sk-proj-0000')
      await click(page, 'Save key')
    },
  }),
  S('connections-peer', `/settings?node=${PEER}#nodes`, 'Connections: managing a peer', {
    note: 'Peer provider card scope note, Disconnect on <peer>.',
  }),
  S('connections-peer-unavailable', `/settings?node=${GONE}#nodes`, 'Connections: an unavailable peer selected', {}),
  S('connections-long', '/settings#nodes', 'Connections: long identities, errors and names', {
    note: 'Long account identity, long provider name, long failure message, many channels.',
    over: {
      '/api/providers': [
        { ...P_ANTHROPIC, identity: 'platform-engineering-shared-automation-account@subsidiary.example-enterprise.com', channels: ['personal', 'work', 'client-hdr', 'oss-maintenance', 'infrastructure-on-call'] },
        { ...P_OPENROUTER, name: 'openrouter-eu-west-dedicated-capacity-pool' },
        { ...P_OPENAI_FAILED, error: 'upstream refused the key: 401 {"error":{"message":"Incorrect API key provided: sk-proj-************************************************************Xq9a. You can find your API key at https://platform.openai.com/account/api-keys.","type":"invalid_request_error","code":"invalid_api_key"}}' },
      ],
      '/api/credentials': {
        credentials: [
          ...CREDENTIALS.credentials,
          { name: 'aws-deploy-role-production-eu-central-1', kind: 'env', provider: null, channels: ['work'], nodes: [PEER, GONE], identity: 'arn:aws:iam::123456789012:role/tracon-deploy-production-eu-central-1', expires_ms: null, env_keys: ['AWS_ACCESS_KEY_ID', 'AWS_SECRET_ACCESS_KEY', 'AWS_SESSION_TOKEN', 'AWS_REGION', 'AWS_ROLE_ARN'] },
        ],
      },
    },
  }),

  // --- The Nodes tab's index of its cards (#1580) -----------------------------
  S('nodes-index', '/settings#nodes', 'Nodes: the index of its cards, Providers marked', {
    note: 'A sticky column beside the cards lists each in page order; after a click on Providers the page scrolls to it, it is marked and the address names it. The default fixtures carry a failed provider, an unhealthy plugin and an MCP server in trouble, so those three entries carry crit bars.',
    sizes: ['desktop'],
    // The window as the click left it: a whole-page shot scrolls back to the top, where the index marks the first card.
    full: false,
    act: async (page) => {
      await page.getByRole('navigation', { name: 'On this page' }).getByRole('link', { name: 'Providers' }).click()
      await page.waitForFunction(() => location.hash === '#nodes/providers')
    },
  }),
  S('nodes-index-phone', '/settings#nodes', 'Nodes on a phone: the "Jump to" select', {
    note: 'No column on a narrow screen: one "Jump to" select under the scope note, listing the same cards.',
    sizes: ['phone'],
  }),
  S('nodes-deep-link', '/settings#nodes/mcp-servers', 'Nodes opened at one card by its address', {
    note: '/settings#nodes/mcp-servers opens the Nodes tab scrolled to MCP servers, its entry marked.',
    sizes: ['desktop'],
    act: async (page) => {
      await page.waitForFunction(() => {
        const card = document.getElementById('mcp-servers')
        return card && Math.abs(card.getBoundingClientRect().top) < 200
      })
    },
  }),
  S('nodes-index-trouble', '/settings#nodes', 'Nodes: trouble lower on the page shown from the top', {
    note: 'A failed provider and an unhealthy plugin instance give the Providers and Plugins entries crit bars, seen without scrolling.',
    sizes: ['desktop'],
    act: async (page) => {
      const index = page.getByRole('navigation', { name: 'On this page' })
      await index.locator('a.tone-crit', { hasText: 'Providers' }).waitFor()
      await index.locator('a.tone-crit', { hasText: 'Plugins' }).waitFor()
    },
  }),

  // --- Plugins ---------------------------------------------------------------
  S('plugins', '/settings#nodes', 'Plugins: installed, with their instances', {
    note: 'One plugin with a ready, an unhealthy and a backing-off instance, and one running nowhere.',
  }),
  S('plugins-logs', '/settings#nodes', 'Plugins: an unhealthy instance\'s logs', {
    note: 'The log view of an instance that crashed until it was marked unhealthy.',
    act: async (page) => {
      await page.getByRole('button', { name: 'Logs', exact: true }).nth(1).click()
      await scrollTo(page, 'unhealthy: not started again')
    },
  }),
  S('plugins-update-current', '/settings#nodes', 'Plugins: checked for an update, up to date', {
    since: '#1077',
    note: 'The node answered that the active build is the latest release already.',
    over: { 'POST /api/plugins/tickets/update': { up_to_date: true, version: '1.2.0', digest: 'e1f2' } },
    act: async (page) => {
      await page.locator('li[data-plugin="tickets"]').getByRole('button', { name: 'Check for update' }).click()
      await page.getByText('Up to date: 1.2.0').waitFor()
    },
  }),
  S('plugins-update-card', '/settings#nodes', 'Plugins: an update card waiting', {
    since: '#1077',
    note: 'sql-review has an update card for 0.4.0 waiting: the row links to it and both buttons are disabled until it is answered.',
    over: {
      '/api/plugins': withPlugin('sql-review', {
        pending: { version: '0.4.0', digest: 'c0ffee', approval_id: 'ap-plugin-update', approval_state: 'pending' },
      }),
    },
  }),
  S('plugins-update-local', '/settings#nodes', 'Plugins: a local archive refused an update', {
    since: '#1077',
    note: 'A plugin installed from a local archive: the node\'s 422 is shown and there is no retry button.',
    over: {
      'POST /api/plugins/notes-index/update': fail(422, 'notes-index was installed from a local archive; add the new archive again to update it'),
    },
    act: async (page) => {
      await page.locator('li[data-plugin="notes-index"]').getByRole('button', { name: 'Check for update' }).click()
      await scrollTo(page, 'add the new archive again')
    },
  }),
  S('plugins-rollback-confirm', '/settings#nodes', 'Plugins: confirming a rollback', {
    since: '#1077',
    note: 'The in-page confirmation names both versions; no card is raised since both builds were approved.',
    act: async (page) => {
      await page.getByRole('button', { name: 'Roll back to 0.3.0' }).click()
      await page.getByRole('group', { name: 'Confirm the rollback' }).waitFor()
    },
  }),
  S('plugins-empty', '/settings#nodes', 'Plugins: none installed', {
    over: { '/api/plugins': { plugins: [] } },
  }),

  // --- Channels --------------------------------------------------------------
  S('channels', '/settings#channels', 'Channels: models, exhaustion policy, archived, meters, customization', {
    since: '#384',
    note: 'The tab shows one channel at a time, picked top right: personal, held by laptop and work-pod, with its phase models, review triggers, "fall back, else pause until reset" with its fallback chosen, the archived scratch, shared notifications and its usage meter well under the ceiling. work and client-hdr have states of their own.',
  }),
  S('channels-work', '/settings#channels', 'Channels: a channel near its ceiling, held by a node that is gone', {
    note: 'work picked: held by three nodes, one of them gone; "pause until reset" with no fallback field; the usage meter near the ceiling with unmetered turns.',
    act: async (page) => {
      await page.getByLabel('Channel to show').selectOption('work')
    },
  }),
  S('channels-client-hdr', '/settings#channels', 'Channels: a model no node offers, and a fallback with none chosen', {
    note: 'client-hdr picked: its execute model (haiku-legacy) is one no node offers; a fallback policy with no fallback model ("Needs a fallback model."); the usage meter at the ceiling.',
    act: async (page) => {
      await page.getByLabel('Channel to show').selectOption('client-hdr')
    },
  }),
  S('channels-search', '/settings#channels', 'Channels: a search model on this machine, still indexing', {
    note: 'Labs `channel-embedding` on: personal is embedded by a local model, 118 of 240 chunks in.',
    over: channelSearch({}),
    act: (page) => scrollTo(page, 'Search'),
  }),
  S('channels-search-typed', '/settings#channels', 'Channels: typing an embedding model no list names', {
    note: 'Another model: the provider and host its text would go to, and the model id typed. Used, it is refused by the model and saved all the same, and the card says so.',
    over: {
      ...channelSearch({ choice: null, model: null, sent_to: null, indexed: 0, chunks: 0 }),
      'PUT /api/channels/*/bindings': { name: 'personal', bindings: {}, handed_to: 0, delivery: { state: 'local', handed_to: 0, error: null }, embedding_error: 'embedding endpoint: 404: The model `text-embedding-3-smal` does not exist' },
    },
    act: async (page) => {
      await page.getByLabel('Embedding model').selectOption({ label: 'another model…' })
      await page.locator('form select:has(option[value=openai])').selectOption('openai')
      await page.getByLabel('Model id').fill('text-embedding-3-smal')
      await page.getByRole('button', { name: 'Use this model' }).click()
      await page.getByText('could not embed with it').waitFor()
      await page.getByLabel('Embedding model').selectOption({ label: 'another model…' })
      await page.locator('form select:has(option[value=openai])').selectOption('openai')
      await page.getByLabel('Model id').fill('text-embedding-3-small')
      await scrollTo(page, 'Search')
    },
  }),
  S('channels-search-unreachable', '/settings#channels', 'Channels: a search model this node has no provider for', {
    note: 'Another node of the channel chose it: search here is by keyword, and the card says why.',
    over: channelSearch({
      choice: 'homelab/qwen3-embedding-0.6b',
      model: null,
      sent_to: null,
      indexed: 0,
      chunks: 0,
      error: 'this node has no provider named `homelab`',
    }),
    act: (page) => scrollTo(page, 'Search'),
  }),
  S('channels-exhaustion-draft', '/settings#channels', 'Channels: choosing a fallback before its model', {
    since: '#384',
    note: 'Switching personal-less "work" to a fallback policy holds it as a draft until a fallback model is picked.',
    act: async (page) => {
      await page.getByLabel('Channel to show').selectOption('work')
      await page.locator('.channel-fields select:has(option[value=fallback])').first().selectOption('fallback')
    },
  }),
  S('channels-model-picker-open', '/settings#channels', 'Channels: fallback model picker open', {
    note: 'The fallback ModelPicker list for client-hdr (no fallback chosen yet): the OpenRouter models its provider offers on that channel.',
    since: '#384',
    over: {
      '/api/nodes': [selfNode({ providers: PROVIDERS.map((p) => (p === P_OPENROUTER ? { ...p, channels: [...p.channels, 'client-hdr'] } : p)) }), peerNode(), goneNode()],
      '/api/providers': PROVIDERS.map((p) => (p === P_OPENROUTER ? { ...p, channels: [...p.channels, 'client-hdr'] } : p)),
    },
    act: async (page) => {
      await page.getByLabel('Channel to show').selectOption('client-hdr')
      await page.locator('.channel-fields input[role=combobox]').last().click()
    },
    sizes: ['desktop'],
  }),
  S('channels-delete-confirm', '/settings#channels', 'Channels: confirm deleting an archived channel', {
    act: async (page) => {
      await page.locator('.srow', { hasText: 'still hold' }).getByRole('button', { name: 'Delete' }).click()
      await scrollTo(page, 'Archived channels')
    },
  }),
  S('channels-empty', '/settings#channels', 'Channels: none yet', {
    note: 'The create form and its empty state; nothing channel-scoped shows until a channel exists.',
    over: { '/api/channels': [], '/api/manifest': { ...MANIFEST, items: [], recorded: null, next: { ...MANIFEST.next, revision: 1, skills: [], instructions: [], agents: [] } } },
  }),
  S('channels-no-models', '/settings#channels', 'Channels: no node offers a model', {
    over: {
      '/api/nodes': [selfNode({ models: [], providers: [] }), peerNode({ models: [] })],
      '/api/channels': CHANNELS.slice(0, 2),
      '/api/manifest': { ...MANIFEST, items: [], recorded: null },
    },
  }),
  S('channels-manifest-refused', '/settings#channels', 'Channels: manifest that will not build', {
    note: 'Skills and instructions card: "will not build", the refusal reason, and item warnings.',
    over: {
      '/api/manifest': {
        ...MANIFEST,
        next: null,
        error: 'agent "reviewer" names model openrouter/claude-opus-legacy-preview-2025-03, which no provider on this node declares; remove the agent or declare the model',
        items: [
          ...MANIFEST.items,
          { channel: 'personal', kind: 'skill', name: 'database-migration-review-with-rollback-plan', source: '/home/op/src/internal-skills/packages/database-migration-review-with-rollback-plan#4f1a9c2e', digest: 'aa01bc23de45', body: '', warnings: ['script scripts/check.sh is not executable', 'SKILL.md is 61 KB; a session reads all of it on every launch'], imported_ms: -600000 },
        ],
      },
      '/api/manifest/text': fail(500, 'unreachable'),
    },
    act: (page) => scrollTo(page, 'Skills and instructions'),
  }),
  S('channels-manifest-remove-refused', '/settings#channels', 'Channels: removing an operator note is refused', {
    note: 'Remove on an operator note answered 422: the reason shows under that note, with the manifest still loaded (#1414).',
    over: {
      '/api/manifest': {
        ...MANIFEST,
        items: [...MANIFEST.items, { channel: 'personal', kind: 'instruction', name: 'run-hounddogreading', source: 'operator', digest: '', body: 'Run `just check`; the dev server is `bun run dev` on port 5173.', warnings: [], imported_ms: -7200000 }],
      },
      'DELETE /api/manifest/*/*': fail(422, 'a name is 1 to 64 letters, digits, `.`, `-` and `_`, starting with a letter or digit'),
    },
    act: async (page) => {
      const row = page.locator('.note-row', { hasText: 'run-hounddogreading' })
      await row.getByRole('button', { name: 'Remove' }).click()
      await row.getByRole('alert').waitFor()
      await row.scrollIntoViewIfNeeded()
    },
  }),
  S('channels-long', '/settings#channels', 'Channels: many channels with long names', {
    note: 'Nine open channels; the one picked has a long name, which the picker, its Archive link and its notifications row carry whole, and the usage meter\'s label cuts short with an ellipsis.',
    act: async (page) => {
      await page.getByLabel('Channel to show').selectOption('client-acme-platform-modernisation-2026')
    },
    over: {
      '/api/channels': [
        ...CHANNELS,
        ...['infrastructure-on-call-rotation-eu', 'oss-maintenance', 'client-acme-platform-modernisation-2026', 'docs', 'experiments', 'reading-list'].map((name, i) => ({
          name,
          nodes: [SELF],
          bindings: i % 2 ? { exhaustion: { policy: 'pause' } } : { phases: { plan: { model: 'anthropic/sonnet' } } },
          ceiling: ceiling(120000 * (i + 1), i % 3 ? 2000000 : null, i % 3 ? 'under' : 'none'),
          archived: null,
        })),
      ],
    },
  }),

  // --- Repositories ----------------------------------------------------------
  S('repositories', '/settings#channels', 'Repositories: two entries, built images', {
    note: 'Dockerfile entry with base and session images ready and sessions given egress, and `commits`/`style` the editor does not show; a pinned image entry with a long digest. Nothing is unsaved, so there is no Save button.',
  }),
  S('repositories-builds', '/settings#channels', 'Repositories: failed, building and warning builds', {
    note: 'Three entries (collapsed by default) — expanded here: failed build with output open, a building one, missing-tool warnings, the github upload caution.',
    over: {
      ...withRepos({
        ...REPO_ENV,
        entries: [
          {
            entry: { ...REPO_ENV.entries[0].entry, egress: ['crates', 'npm', 'github'] },
            builds: [
              build({ status: 'failed', error: 'step 7/12 RUN cargo install cargo-nextest --locked: exit status 101', finished_ms: -60000, log_tail: '#7 41.20    Compiling cargo-nextest v0.9.104\n#7 58.03 error: linker `cc` not found\n#7 58.03   |\n#7 58.03   = note: No such file or directory (os error 2)\n#7 58.10 error: could not compile `cargo-nextest` (bin "cargo-nextest") due to 1 previous error\n#7 ERROR: process "/bin/sh -c cargo install cargo-nextest --locked" did not complete successfully: exit code: 101' }),
            ],
          },
          {
            entry: { path: 'github.com/op/site', dockerfile: 'Dockerfile.dev', context: '.', prepare: ['composer install --no-interaction', 'npm ci'], egress: ['packagist', 'npm'], checks: [] },
            builds: [build({ id: 'b-3', repo_path: '/var/lib/tracon/repos/github.com/op/site', status: 'building', source_commit: 'b1e2d3c4a5f60718293a4b5c6d7e8f9012345678', finished_ms: null })],
          },
          {
            entry: { path: '/home/op/src/ledger-etl', dockerfile: '.devcontainer/Dockerfile', prepare: ['uv sync --frozen', 'just setup-db'], egress: ['pypi'] },
            builds: [build({ id: 'b-4', repo_path: '/home/op/src/ledger-etl', warnings: ['just', 'psql'] })],
          },
        ],
      }),
    },
    act: async (page) => {
      for (const d of await page.locator('details.entry').all()) await d.evaluate((el) => (el.open = true))
      await page.locator('.builds details').first().evaluate((el) => (el.open = true))
    },
  }),
  S('repositories-tools-image', '/settings#channels', "Repositories: the node's tools image, built", {
    note: '`[sandbox] build` names steps: its image sits above the entries, and step-built entries say they build on it.',
    over: withRepos({
      ...REPO_ENV,
      tools: {
        steps: ['apt-get update', 'apt-get install -y --no-install-recommends just libssl-dev'],
        hosts: ['snapshot.ubuntu.com', 'archive.ubuntu.com', 'security.ubuntu.com'],
        build: build({ id: 't-1', repo_path: '', kind: 'tools', source_ref: '', source_commit: '', image: 'localhost/tracon-tools@sha256:7d2e…' }),
        image: 'localhost/tracon-tools@sha256:7d2e…',
        refused: null,
        busy: false,
      },
      entries: [
        ...REPO_ENV.entries,
        {
          entry: { path: 'github.com/op/site', build: ['apt-get install -y --no-install-recommends hugo'], egress: ['apt'] },
          builds: [build({ id: 'b-5', repo_path: '/var/lib/tracon/repos/github.com/op/site', tools_image: 'localhost/tracon-tools@sha256:7d2e…' })],
        },
      ],
    }),
  }),
  S('repositories-tools-image-failed', '/settings#channels', "Repositories: the node's tools image failed a step", {
    note: 'A failed step is named with its exit status; sessions and builds are refused with that until it is built again.',
    over: withRepos({
      ...REPO_ENV,
      tools: {
        steps: ['apt-get update', 'apt-get install -y --no-install-recommends jusst'],
        hosts: ['snapshot.ubuntu.com'],
        build: build({
          id: 't-2',
          repo_path: '',
          kind: 'tools',
          source_ref: '',
          source_commit: '',
          image: '',
          status: 'failed',
          error: 'build step 2 failed (exit 100): podman build exited 100',
          log_tail: 'STEP 5/7: RUN ["/bin/sh","-ec","apt-get install -y --no-install-recommends jusst"]\nE: Unable to locate package jusst\nError: building at STEP "RUN ...": exit status 100',
        }),
        image: null,
        refused: "the node's tools image ([sandbox] build) did not build: build step 2 failed (exit 100): podman build exited 100; `tracon repo build --tools` tries again",
        busy: false,
      },
    }),
    act: async (page) => {
      await page.locator('.tools details').first().evaluate((el) => (el.open = true))
    },
  }),
  S('repositories-empty', '/settings#channels', 'Repositories: no entries', {
    over: withRepos({ ...REPO_ENV, entries: [] }),
  }),
  S('repositories-new-invalid', '/settings#channels', 'Repositories: a new entry with problems', {
    note: 'Added a third entry: the two saved ones collapse, the new one is open with no repository named and a pinned image left empty; the first problem shows beside the disabled Save.',
    act: async (page) => {
      await click(page, '+ Add a repository')
      await page.locator('details.entry').last().locator('select').first().selectOption('image')
    },
  }),
  S('repositories-new-collapses', '/settings#channels', 'Repositories: typing a path into a third entry collapses it', {
    note: 'Bug: with three or more entries, `open={!form.path || forms.length <= 2}` closes the new entry on its first keystroke.',
    act: async (page) => {
      await click(page, '+ Add a repository')
      await page.locator('details.entry').last().locator('input').first().fill('github.com/op/orbit')
    },
  }),
  S('repositories-error', '/settings#channels', 'Repositories: table could not be read', {
    over: { '/api/repos/environments': fail(500, 'node.toml does not parse: TOML parse error at line 48, column 1: duplicate key `path` in table `repo`') },
  }),
  S('repositories-loading', '/settings#channels', 'Repositories: reading', {
    over: { '/api/repos/environments': never },
    sizes: ['desktop'],
  }),

  // --- Devices & notifications (in Access & devices) ----------------------------------------------
  S('devices', '/settings#device', 'Devices: push off, three registered devices', {
    note: 'One device is this browser, one fails, one has a long user agent.',
    init: pushStub(),
    act: async (page) => {
      await scrollTo(page, 'Registered devices')
    },
  }),
  S('devices-on', '/settings#device', 'Devices: push on, test accepted', {
    init: pushStub({ subscribed: true }),
    over: {
      // The page renews this browser's subscription on load.
      'POST /api/push/subscriptions': { id: 'd-1' },
      'POST /api/push/test': { sent: [{ id: 'd-1', outcome: 'accepted', service_accepted: true }, { id: 'd-2', outcome: 'accepted', service_accepted: true }, { id: 'd-3', outcome: 'gone (410)', service_accepted: false }] },
    },
    act: (page) => click(page, 'Send a test'),
  }),
  S('devices-denied', '/settings#device', 'Devices: enrolment stopped at the permission prompt', {
    since: '#403',
    note: 'The failure note is now red and names the stage: notifications blocked for this site.',
    init: pushStub({ permission: 'denied' }),
    act: (page) => page.getByRole('checkbox', { name: /^Push from / }).click(),
  }),
  S('devices-push-service', '/settings#device', 'Devices: the browser push service refused', {
    since: '#403',
    init: pushStub({ subscribeError: ['AbortError', 'Registration failed - push service error'] }),
    act: (page) => page.getByRole('checkbox', { name: /^Push from / }).click(),
  }),
  S('devices-node-failed', '/settings#device', 'Devices: the node did not record the device', {
    since: '#403',
    note: 'A 500 from POST /api/push/subscriptions: "its storage failed: …".',
    init: pushStub(),
    over: { 'POST /api/push/subscriptions': fail(500, 'database is locked') },
    act: (page) => page.getByRole('checkbox', { name: /^Push from / }).click(),
  }),
  S('devices-unsupported', '/settings#device', 'Devices: push not available, none registered', {
    init: pushStub({ noPush: true }),
    over: { '/api/push/subscriptions': { devices: [] } },
  }),

  // --- Labs ------------------------------------------------------------------
  S('labs', '/settings#everywhere', 'Labs: features behind a flag, one on', {
    note: 'Two flags, one turned on; each toggle carries its description and the release that added it.',
    over: {
      '/api/labs': {
        flags: [
          { id: 'sample-on', title: 'Session timeline', description: 'Shows a session as a timeline of its turns beside the transcript.', added_in: '0.81.0', on: true },
          { id: 'sample-off', title: 'Review summaries', description: 'Writes a short summary at the top of each review before you open the diff.', added_in: '0.81.0', on: false },
        ],
        scope: 'mesh',
        writable: true,
        refused: null,
      },
    },
    act: async (page) => {
      await scrollTo(page, 'Session timeline')
    },
    full: false,
  }),
  S('labs-not-holder', '/settings#everywhere', 'Labs: on a node without the operator key', {
    note: 'The toggles are read-only and say where to change them.',
    over: {
      '/api/labs': {
        flags: [{ id: 'sample-on', title: 'Session timeline', description: 'Shows a session as a timeline of its turns beside the transcript.', added_in: '0.81.0', on: true }],
        scope: 'mesh',
        writable: false,
        refused: 'Labs is signed by the operator key for every node; turn it on or off on a node that holds it',
      },
    },
    act: async (page) => {
      await scrollTo(page, 'Session timeline')
    },
    full: false,
  }),

  // --- Mesh ------------------------------------------------------------------
  S('mesh', '/settings#everywhere', 'Mesh: paired, members, hub summaries', {
    note: 'Hub row, three members (one on an older release with mismatched app/wire/policy), invite and share cards, hub summaries current/partial.',
  }),
  S('mesh-unreachable', '/settings#everywhere', 'Mesh: hub unreachable with errors and backlog', {
    note: 'The refusal names its sender by a 64-hex id: on a phone it breaks rather than widening the page.',
    over: {
      '/api/mesh': { ...MESH, hub: { state: 'unreachable', since_ms: -1500000 }, last_ok_ms: -1500000, queued: 37, delivered_since_reconnect: 0, undecryptable: 2, held: 1, last_error: 'connect wss://hub.example.net/v1/relay: tls handshake eof after 10 s', last_refusal: 'command from 2b310f36c18605ac9ab367ec3abe4fe9aaa6aee04e64db98b0ea364e5e6b3013: this command expired 43s ago, after its sender stopped waiting; it was not run' },
    },
    full: false,
  }),
  S('mesh-unpaired-locked', '/settings#everywhere', 'Mesh: not paired, admin locked', {
    note: 'Join form, first-node setup expanded, administrator access asking for a token, mesh administration with nothing to show.',
    over: {
      '/api/mesh': MESH_OFF,
      '/api/nodes': [selfNode()],
      '/api/admin/access': { authenticated: false, token_configured: true, local: true },
      '/api/admin/mesh': fail(401, 'administrator access required'),
    },
  }),
  S('mesh-first-node-prepared', '/settings#everywhere', 'Mesh: first node prepared, join log failed', {
    note: 'This node made home, with where it listens; a failed join attempt log above.',
    over: {
      '/api/mesh': MESH_OFF,
      '/api/nodes': [selfNode()],
      '/api/admin/access': { authenticated: false, token_configured: false, local: true },
      '/api/admin/mesh': fail(401, 'administrator access required'),
      'POST /api/mesh/init': { home_url: 'https://mesh.example.net', home_listen: '127.0.0.1:7430', node_id: SELF, restart_required: true },
      'POST /api/mesh/enroll': {},
      '/api/mesh/enroll': { lines: ['resolving hub.example.net', 'fetching invitation 7Q4-K2M', 'checking hub identity'], done: true, error: 'invitation 7Q4-K2M has expired; ask for a new one with `tracon mesh invite`', channels: [], restart_required: false },
    },
    act: async (page) => {
      await page.getByPlaceholder('full invitation URL').fill('https://hub.example.net/join#7Q4-K2M')
      await click(page, 'Join hub')
      await page.waitForTimeout(300)
      await page.getByPlaceholder('https://mesh.example.org').fill('https://mesh.example.net')
      await click(page, 'Make this node home')
    },
  }),
  S('mesh-invitation-received', '/settings#everywhere', 'Mesh: invitation answered, fingerprint check', {
    over: {
      'POST /api/admin/mesh/invitations': {
        code: 'inv-7q4k2m',
        display_code: '7Q4-K2M',
        url: 'https://hub.example.net/join#7Q4-K2M.eyJodWIiOiJodWIuZXhhbXBsZS5uZXQiLCJleHAiOjE3OTk5OTk5OTl9',
        qr_svg: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 29 29" width="160" height="160"><rect width="29" height="29" fill="#fff"/><path d="M1 1h7v7H1zM21 1h7v7h-7zM1 21h7v7H1zM10 3h2v2h-2zM13 5h3v1h-3zM10 10h9v9h-9zM21 12h2v5h-2zM3 11h4v2H3zM12 22h5v3h-5zM20 20h3v3h-3zM24 24h3v3h-3z" fill="#000"/></svg>',
        channels: ['@mesh', 'work'],
        expires_at: Date.now() + 900000,
        state: 'received',
        received: { node_id: 'e5a1…', name: 'ci-runner-03' },
        received_fingerprint: 'SHA256:mT4p Q9xa 2LvK 8dRz 0bWc',
        own_fingerprint: 'SHA256:q3x9 Lw0b 8Yk2 mH7t R1cV',
      },
    },
    act: async (page) => {
      await page.locator('.choices').first().getByLabel(/work/).check()
      await click(page, 'Create invitation for selected channels')
      await scrollTo(page, 'Fingerprint check required')
    },
  }),
  S('mesh-invitations-listed', '/settings#everywhere', 'Mesh: invitations kept by the node, on any device', {
    note: 'Read from GET /api/admin/mesh/invitations on load (#1653): one waiting with its URL and QR, one answered with both fingerprints and how long the joining node still waits (it is also a card on Home), one expired.',
    over: {
      '/api/admin/mesh/invitations': {
        invitations: [
          { code: 'B2HN6TQW', display_code: 'B2HN 6TQW', url: 'https://hub.example.net/#enroll=B2HN6TQW', qr_svg: null, channels: ['@mesh', 'personal'], expires_at: Math.floor(Date.now() / 1000) + 3000, created_ms: -120000, state: 'waiting', received: null, received_ms: null, received_fingerprint: null, deadline_ms: null, own_fingerprint: 'q3x9 Lw0b 8Yk2 mH7t R1cV', card: null },
          { code: '7KQ4M2XA', display_code: '7KQ4 M2XA', url: 'https://hub.example.net/#enroll=7KQ4M2XA', qr_svg: null, channels: ['@mesh', 'work'], expires_at: Math.floor(Date.now() / 1000) + 3000, created_ms: -900000, state: 'received', received: { node_id: 'e5a1'.repeat(16), name: 'ci-runner-03', facts: 'x86_64 linux' }, received_ms: -60000, received_fingerprint: 'mT4p Q9xa 2LvK 8dRz 0bWc', deadline_ms: 510000, own_fingerprint: 'q3x9 Lw0b 8Yk2 mH7t R1cV', card: 'mesh-card-2' },
          { code: 'Z9PL3RCE', display_code: 'Z9PL 3RCE', url: 'https://hub.example.net/#enroll=Z9PL3RCE', qr_svg: null, channels: ['@mesh', 'work'], expires_at: Math.floor(Date.now() / 1000) - 3600, created_ms: -86400000, state: 'expired', received: null, received_ms: null, received_fingerprint: null, deadline_ms: null, own_fingerprint: 'q3x9 Lw0b 8Yk2 mH7t R1cV', card: null },
        ],
      },
    },
    act: async (page) => {
      await scrollTo(page, 'Fingerprint check required')
    },
  }),
  S('mesh-enroll-resumed', '/settings#everywhere', 'Mesh: a running enrolment shown again after a reload', {
    note: 'GET /api/mesh/enroll is read on load (#1653): the lines so far, with the inviter fingerprint to compare, without pressing Join again.',
    over: {
      '/api/mesh': MESH_OFF,
      '/api/nodes': [selfNode()],
      '/api/admin/access': { authenticated: false, token_configured: false, local: true },
      '/api/admin/mesh': fail(401, 'administrator access required'),
      '/api/mesh/enroll': { lines: ['joining https://hub.example.net', 'invited by node 9f31c6a8 · fingerprint q3x9 Lw0b 8Yk2 mH7t R1cV', 'compare that fingerprint with the one the inviting node shows', 'waiting to be admitted (up to 10 minutes)'], done: false, error: null, channels: [], restart_required: false },
    },
  }),
  S('mesh-confirms', '/settings#everywhere', 'Mesh: unpair and remove-member confirmations', {
    act: async (page) => {
      await click(page, 'Unpair', { exact: true })
      await click(page, 'Remove member…')
    },
  }),

  // --- Permissions & policies ------------------------------------------------
  S('policies', '/settings#everywhere', 'Policies: signed policy and its rollouts', {
    note: 'Installed and running policy with its key holders, and the rollout history opened: the newest rollout shown, the settled v11 folded behind "Show 1 older rollout". Local grants are on Nodes now (the policies-grant states).',
    act: async (page) => {
      await page.locator('details.hist').evaluate((el) => (el.open = true))
    },
  }),
  S('policies-rollouts-older', '/settings#everywhere', 'Policies: older rollouts shown', {
    note: 'Rollout history opened, Show 1 older rollout clicked: the settled v11 rollout with its rejected target, then Hide older rollouts.',
    act: async (page) => {
      await page.locator('details.hist').evaluate((el) => (el.open = true))
      await click(page, 'Show 1 older rollout')
      await scrollTo(page, 'Hide older rollouts')
    },
  }),
  S('policies-shipped', '/settings#everywhere', 'Policies: a newer policy ships with this build', {
    note: 'One status line (v12 · trusted · from laptop · key holders), and the banner "v13 ships with this build" with its rule changes and one Preview. Nothing is signed.',
    since: '#1417',
    over: { '/api/admin/policy': POLICY_12_WITH_READS },
  }),
  S('policies-edit', '/settings#everywhere', 'Policies: the shipped policy previewed as a diff', {
    note: 'Preview opens a unified diff of installed v12 against v13, unchanged runs folded, with chips for the added and changed rules, Diff/Edit tabs and one Sign & install v13.',
    since: '#1417',
    over: { '/api/admin/policy': POLICY_12_WITH_READS },
    act: async (page) => {
      await click(page, 'Preview', { exact: true })
      await page.locator('.cm-editor').first().waitFor()
    },
  }),
  S('policies-edit-file', '/settings#everywhere', 'Policies: the previewed policy edited as a file', {
    note: 'Edit shows the whole file in the same editor; an edit marks the title (edited) and offers Reset to shipped.',
    since: '#1417',
    over: { '/api/admin/policy': POLICY_12_WITH_READS },
    act: async (page) => {
      await click(page, 'Preview', { exact: true })
      await page.getByRole('radio', { name: 'Edit' }).click()
      const content = page.locator('.cm-content').first()
      await content.click()
      await page.keyboard.press('Control+End')
      await page.keyboard.type('\n# reviewed on the laptop\n')
    },
  }),
  S('policies-behind', '/settings#everywhere', 'Policies: signed here, the mesh behind', {
    note: 'v13 installed on this node; the banner says 1 node runs v12 with one Push v13 to 1 node, and each node has a row with its version pill.',
    since: '#1417',
    over: { '/api/admin/policy': POLICY_13_BEHIND },
  }),
  S('policies-behind-diff', '/settings#everywhere', "Policies: a node's policy against this node's", {
    note: "Diff on work-pod's row reads its bundle through it and shows v12 there against v13 here.",
    since: '#1417',
    over: {
      '/api/admin/policy': POLICY_13_BEHIND,
      '/api/nodes/*/admin/admin/policy': POLICY_12_WITH_READS,
    },
    act: async (page) => {
      await click(page, 'Diff', { exact: true })
      await page.locator('.nodes .cm-editor').first().waitFor()
    },
  }),
  S('policies-pushed', '/settings#everywhere', 'Policies: pushed, the node not yet confirmed', {
    note: 'After Push: work-pod shows sending…, the banner says Applied shows once each node confirms, and the new rollout is in the history fold.',
    since: '#1417',
    over: {
      '/api/admin/policy': {
        ...POLICY_13_BEHIND,
        nodes: [POLICY_13_BEHIND.nodes[0], { ...POLICY_13_BEHIND.nodes[1], standing: 'sending' }],
        rollouts: [
          {
            id: 'ro-13',
            bundle_sha256: SHA_13,
            policy_version: 13,
            source_node: SELF,
            created_ms: -20000,
            updated_ms: -18000,
            targets: [{ node_id: PEER, status: 'sent', confirmation: 'unconfirmed', compatibility: 'unknown_or_legacy', detail: null, attempts: 1, last_sent_ms: -18000, acknowledged_ms: null }],
          },
          ...POLICY.rollouts,
        ],
      },
    },
    act: (page) => page.locator('details.hist').evaluate((el) => (el.open = true)),
  }),
  S('policies-key-elsewhere', '/settings#everywhere', 'Policies: this node does not hold the operator key', {
    note: 'The preview still opens, and in place of Sign the panel names the node that holds the key.',
    since: '#1293',
    over: { '/api/admin/policy': { ...POLICY_12_WITH_READS, signing_key_present: false, key_holders: [{ node_id: PEER, name: 'work-pod', is_self: false }] } },
    act: async (page) => {
      await click(page, 'Preview', { exact: true })
      await page.locator('.cm-editor').first().waitFor()
    },
  }),
  S('policies-uninitialized', '/settings#everywhere', 'Policies: nothing installed, untrusted, no grants', {
    over: {
      '/api/admin/policy': { ...POLICY, installed: null, running: { version: 0, rule_count: 0, trusted: false }, trust_identity: null, installation: null, rollouts: [], signing_key_present: false },
      '/api/authority/grants': { policy: { version: 0, rules: [], trusted: false }, grants: [] },
    },
    act: (page) => page.locator('details.initialize').evaluate((el) => (el.open = true)),
  }),
  S('policies-installed-error', '/settings#everywhere', 'Policies: installed files fail verification, apply conflict', {
    over: {
      '/api/admin/policy': { ...POLICY, installed_error: 'signature does not verify against trust identity ed25519:7HqP4mZ0bN9xVv2Kc8sTq1yWf6eR3uLa5jDg0oIhc2Lw (policy.toml modified at 2026-10-07 22:14)' },
    },
  }),
  S('policies-error', '/settings#everywhere', 'Policies: status unavailable, admin locked', {
    over: {
      '/api/admin/access': { authenticated: false, token_configured: true, local: false },
      '/api/admin/policy': fail(401, 'administrator access required'),
    },
  }),
  S('policies-grant-invalid', '/settings#nodes', 'Policies: new grant with nothing filled in', {
    note: 'Review grant with no target or reason raises the page-level error banner, far above the form.',
    act: async (page) => {
      await click(page, 'Review grant')
    },
  }),
  S('policies-grant-confirm', '/settings#nodes', 'Policies: terminal grant, then its confirmation', {
    note: 'Terminal grant target format with its help icon, advanced scope open, then the exact-grant confirmation.',
    act: async (page) => {
      const action = page.locator('label').filter({ has: page.locator('span', { hasText: /^Action$/ }) })
      await action.locator('select').selectOption('terminal')
      await page.locator('details.advanced-grant').evaluate((el) => (el.open = true))
      await page.getByPlaceholder('limit to one session id').fill('s-run')
      await page.getByPlaceholder('github:owner/repo:pr:42').fill('terminal:s-run:/workspaces/s-run/orbit')
      await page.getByPlaceholder('why this exact scoped action is needed').fill('Reproduce the flaky integration test by hand.')
      await scrollTo(page, 'Session required')
    },
  }),
  S('policies-grant-confirmed-step', '/settings#nodes', 'Policies: confirm this exact local grant', {
    act: async (page) => {
      await page.getByPlaceholder('github:owner/repo:pr:42').fill('github:op/orbit:pr:418')
      await page.getByPlaceholder('why this exact scoped action is needed').fill('Merge after the release PR lands.')
      await click(page, 'Review grant')
      await scrollTo(page, 'Confirm this exact local grant')
    },
  }),

  // --- Data (#402) -------------------------------------------------------------
  S('data', '/settings#nodes', 'Data: what the node holds, kind by kind', {
    since: '#402',
    note: 'Totals line, per-kind counts and sizes (GB workspaces, a single memory), delete links and propagation text.',
  }),
  S('data-empty', '/settings#nodes', 'Data: a fresh node', {
    since: '#402',
    over: { '/api/maintenance/data': { database_bytes: 98304, total_bytes: 98304, holdings: DATA.holdings.map((h) => ({ ...h, count: 0, bytes: 0 })) } },
  }),
  S('data-error', '/settings#nodes', 'Data: inventory failed', {
    since: '#402',
    over: { '/api/maintenance/data': fail(500, 'walking /home/op/.local/state/tracon/workspaces: permission denied (os error 13) at workspaces/s-8c1f/node_modules/.cache') },
  }),
  S('data-loading', '/settings#nodes', 'Data: counting', {
    since: '#402',
    over: { '/api/maintenance/data': never },
    sizes: ['desktop'],
  }),

  // --- System and Access (Maintenance was split between them) -----------------
  // The ids keep their old `maintenance` names so the audit history lines up.
  S('maintenance', '/settings#nodes', 'System: configuration, boundary, service, harnesses, storage, data', {
    note: 'Two harnesses (native image stale), service capabilities, the Restart card, runtime storage and the data inventory. The session transfer inbox is on Sessions now (transfer-inbox).',
  }),
  S('maintenance-machine-room', '/settings#nodes', "System: a Podman node's sessions and checks against their limits", {
    note: 'A rechecked Podman runtime is not measured for memory (#1581): it shows sessions and checks running against max_sessions and max_checks, the checks at their limit.',
    over: {
      'POST /api/admin/maintenance/boundary-check': {
        state: 'ready',
        checks: { checks: [] },
        providers: [{
          provider: 'podman',
          verified: true,
          lines: [],
          load: { sessions: 1, max_sessions: 4, checks: 2, max_checks: 2 },
        }],
      },
    },
    act: async (page) => {
      await page.getByRole('button', { name: 'Recheck runtime boundary' }).click()
      await scrollTo(page, '2 of 2 running')
    },
  }),
  S('access', '/settings#nodes', 'Access & devices: operator token, administrator access, devices, your own harness', {
    note: 'What was the top and the tail of Maintenance (operator access, external harness MCP lines per channel) with Devices & notifications between.',
  }),
  S('maintenance-refused', '/settings#nodes', 'System: boundary refused, harness mismatch', {
    note: 'Node refused because the Podman gateway service is stopped (#377 starts it when found stopped; this is the case it could not), a harness version mismatch, service state unknown. There is no setup button: the node sets its boundary up as it starts, and `tracon setup` is the manual trigger.',
    over: {
      '/api/nodes': [
        selfNode({
          state: 'refused',
          failed_check: 'gateway',
          failed_detail: 'tracon-gateway.service is inactive (failed) and did not start: podman exited 125: network tracon-boundary not found',
          harnesses: [{ ...HARNESSES[0], found: '2.4.9', mismatch: true }, { ...HARNESSES[1], image_state: 'missing', found: null }],
        }),
        peerNode(),
      ],
      '/api/admin/maintenance': {
        ...MAINTENANCE,
        active_sessions: 0,
        service: { ...MAINTENANCE.service, state: { state: 'unknown', detail: 'systemctl --user is-active returned no answer within 5 s' } },
        boundary: selfNode({ state: 'refused' }),
      },
    },
  }),
  S('restart-confirm', '/settings#nodes', 'System: Restart with a turn running and a live session', {
    since: '#995',
    note: 'Settings › System › Restart with nothing changed in node.toml: the one Restart, after reading the status again, names the running turn and the live sessions and offers to wait for them, end them now, or cancel.',
    over: {
      '/api/restart': {
        config: { boot_hash: CONFIG_FILE.hash, hash: CONFIG_FILE.hash, keys: [], unparseable: false },
        restart: { available: true, mechanism: 'exit for the container to be restarted', reason: null },
        plan: null,
        busy: { turns: ['s-busy'], checks: 0, reviews: 0, plugins: [] },
        closing: [
          { id: 's-busy', channel: 'personal', repo_path: '/home/op/src/tracon', branch: 'feat/restart-card', state: 'running', turn_active: true },
          { id: 's-idle', channel: 'work', repo_path: '/home/op/src/infra', branch: 'fix/probe', state: 'idle', turn_active: false },
        ],
        last_error: null,
      },
    },
    act: async (page) => {
      // The node's own Restart, not a plugin instance's.
      const card = page.locator('section.card').filter({ has: page.locator('h3').filter({ hasText: /^Restart/ }) })
      await card.first().getByRole('button', { name: 'Restart', exact: true }).first().click()
    },
  }),
  S('maintenance-reconciling', '/settings#nodes', 'System: the node setting up its boundary after an update', {
    note: 'Refused while the node rebuilds an out-of-date harness image itself: a quiet banner instead of the isolation failure, no remedy to follow, the image notes saying it is being rebuilt.',
    over: {
      '/api/nodes': [
        selfNode({
          state: 'refused',
          reconciling: true,
          failed_check: 'runtime',
          failed_detail: 'image localhost/tracon-harness-claude is out of date; the node is rebuilding it; the node is setting up its boundary and checks again when it finishes',
          harnesses: [{ ...HARNESSES[0], image_state: 'stale', found: null }, { ...HARNESSES[1], found: null }],
        }),
        peerNode(),
      ],
    },
  }),
  S('maintenance-no-runtime', '/settings#nodes', 'System: a node that declares no runtime', {
    since: '#1547',
    note: 'No `[runtime.<name>]` table: no isolation failure and no critical banner; the Runtime boundary card says the node runs no sandboxes, and the peer runs its sessions.',
    over: {
      '/api/nodes': [
        selfNode({
          state: 'off',
          failed_check: null,
          failed_detail: 'no runtime: this node runs no sandboxes',
          runtimes: [],
        }),
        peerNode(),
      ],
    },
  }),
  S('maintenance-setup-disk-full', '/settings#nodes', 'System: the boundary setup ran out of disk and is not retried', {
    since: '#1549',
    note: 'A setup that failed with ENOSPC is not retried unchanged: the note says so and where to find room, with Set up again. The remedy is the node\'s own (#1548), for a full disk rather than the Podman wording.',
    over: {
      '/api/nodes': [
        selfNode({
          state: 'refused',
          failed_check: 'runtime',
          failed_detail: 'harness bundle: io: No space left on device (os error 28)',
          remedy: 'the disk is full: `tracon gc` lists what can be reclaimed, the image builder\'s cache included (`tracon gc --builder --apply`), or grow the volume; then Set up again under Settings › Nodes',
          setup: {
            error: 'harness bundle: io: No space left on device (os error 28)',
            failures: 1,
            retry_at_ms: null,
            stopped: true,
            disk_full: true,
          },
        }),
        peerNode(),
      ],
    },
  }),
  // --- Configuration ---------------------------------------------------------
  S('config', '/settings#nodes', 'Configuration: every node.toml table', {
    since: 'PR 17',
    note: 'Collapsed tables in schema order; [[repo]] and providers are left to their own screens.',
  }),
  S('config-session', '/settings#nodes', 'Configuration: a table open, two keys edited', {
    since: 'PR 17',
    note: 'Live and restart badges, units and magnitudes, "Was …" on an edited key, the unsaved count, Save named for the table.',
    act: async (page) => {
      await page.locator('[data-section="session"] > summary').click()
      await page.locator('[data-section="session"] input[id$="budget_tokens"]').fill('3500000')
      await page.locator('[data-section="session"] input[id$="permission_timeout_secs"]').fill('1800')
      // Past the page's height cap: the cut is kept around where this leaves
      // the window, so centre the table's Save there, with the table above it.
      await page.locator('[data-section="session"] .acts.save').evaluate((el) => el.scrollIntoView({ block: 'center' }))
    },
  }),
  S('config-refused', '/settings#nodes', 'Configuration: a save refused, key by key', {
    since: 'PR 17',
    note: 'The path guard refuses publish.gh: the reason sits under the key, and the table says why the save did not go.',
    over: {
      'PATCH /api/config': {
        status: 422,
        body: { error: { code: 422, kind: 'refused', message: 'publish.gh: refused', fields: [{ field: 'publish.gh', message: '"/home/op/bin/gh": its directory is writable by the node\'s own user, so an agent could replace what it runs' }] } },
      },
    },
    act: async (page) => {
      await page.getByLabel('Find a key').fill('publish')
      await page.locator('input[id="cfg-publish-gh"]').fill('/home/op/bin/gh')
      await click(page, 'Save [publish]')
      await page.getByRole('alert').first().waitFor()
    },
  }),
  S('config-conflict', '/settings#nodes', 'Configuration: node.toml changed underneath', {
    since: 'PR 17',
    note: 'The save meets a 409; the file is read again with the edit kept, and the key changed on both sides is named with both values.',
    init: afterSave,
    over: {
      '/api/config': (req) => (req.query.moved ? MOVED : CONFIG),
      'PATCH /api/config': fail(409, 'node.toml changed since it was read; read it again and decide against what it is now'),
    },
    act: async (page) => {
      await page.locator('[data-section="session"] > summary').click()
      await page.locator('[data-section="session"] input[id$="budget_tokens"]').fill('3500000')
      await click(page, 'Save [session]')
      await page.getByText('Changed on the node too').waitFor()
      await scrollTo(page, '[session]')
    },
  }),
  S('mesh-runtime-limits', '/settings#everywhere', 'Nodes: what each one can run', {
    since: '#1281',
    note: 'Each node lists its runtimes: what a session gets, how many at once and whether it is ready, each limit with the key that sets it. The gone node is an older build: limits unknown.',
    over: {
      '/api/nodes': [
        selfNode({
          runtimes: [
            { runtime: 'kubernetes', tier: 'container', default: true, cpu: 1, memory_bytes: 2 * 2 ** 30, disk_bytes: 10 * 2 ** 30, max_sessions: 2, ready: true, limits: true },
          ],
        }),
        peerNode({ runtimes: [{ runtime: 'podman', tier: 'container', default: true, cpu: 8, memory_bytes: 16 * 2 ** 30, max_sessions: 3, ready: true, limits: true }] }),
        goneNode(),
      ],
    },
  }),
  S('mesh-runtime-unknown', '/settings#everywhere', "Nodes: a peer's runtime this build has never heard of", {
    note: "work-pod runs a newer release whose `sprites` runtime this interface carries nothing for: it is named and described as the peer's row says (\"Fly Sprites\", microVM), with its figures and keys like any other.",
    over: {
      '/api/nodes': [
        selfNode(),
        peerNode({
          runtimes: [
            {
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
            },
          ],
        }),
      ],
    },
  }),
  S('config-remote', '/settings#nodes', 'Configuration: reached remotely', {
    since: 'PR 17',
    note: 'Not loopback: keys only the host changes are disabled with "Edit at the node" and the reason; the rest edit, confirmed with a passkey.',
    over: { '/api/nodes': [selfNode({ loopback: false }), peerNode(), goneNode()] },
    act: async (page) => {
      await page.getByLabel('Find a key').fill('image')
      await scrollTo(page, '[sandbox]')
    },
  }),
  S('config-advanced', '/settings#nodes', 'Configuration: Advanced, the file as the node reads it', {
    since: 'PR 17',
    act: async (page) => {
      await page.getByTestId('config-advanced').locator('summary').click()
      await scrollTo(page, 'node.toml as the node reads it')
    },
  }),
  S('maintenance-config-error', '/settings#nodes', 'Configuration: node.toml unreadable', {
    note: 'The form says why; Your own harness (under Access) says it cannot tell whether it is on, rather than loading forever.',
    over: { '/api/config': fail(500, 'TOML parse error at line 48, column 1\n   |\n48 | path = "github.com/op/orbit"\n   | ^\nduplicate key `path` in table `repo`') },
  }),
  S('maintenance-token-confirm', '/settings#nodes', 'Access: create or rotate operator access', {
    act: async (page) => {
      await page.getByPlaceholder('https://node.tailnet.ts.net').fill('https://laptop.tail0a1b2.ts.net')
      await click(page, 'Create or rotate token')
      await scrollTo(page, 'Create or replace operator access?')
    },
    full: false,
  }),
  S('maintenance-storage', '/settings#nodes', 'System: reclaimable storage found', {
    over: {
      // A node's answer carries the schedule beside what it found.
      'POST /api/maintenance/storage': {
        scheduled: { every_secs: 86400, next_ms: 4 * 3_600_000, last: null },
        scheduled_line: 'automatic sweep: none since the node started; next in 4h, every 1d',
        applied: false,
        items: [
          { kind: 'volume', name: 'tracon-ws-s-8c1f0e2a', remove: true, reason: 'session s-8c1f0e2a archived 9 days ago' },
          { kind: 'directory', name: '/home/op/.local/state/tracon/workspaces/s-3be91d07-orbit-fix-flaky-integration-test-on-ci', remove: true, reason: 'session archived 2 days ago' },
          { kind: 'volume', name: 'tracon-cache-cargo-orbit', remove: true, reason: 'dependency cache; rebuilt when next needed' },
          { kind: 'volume', name: 'tracon-ws-s-run', remove: false, reason: 'session s-run is running' },
          { kind: 'sandbox', name: 'tracon-1234abcd-h-0f3a9c2e', remove: true, reason: 'no open session of this node runs in it' },
          { kind: 'sandbox', name: 'tracon-1234abcd-h-s-run', remove: false, reason: 'an open session runs in it (tracon-h-s-run)' },
        ],
      },
    },
    act: async (page) => {
      await page.getByLabel(/Include dependency caches/).check()
      await click(page, 'Find reclaimable storage')
      await page.waitForTimeout(200)
      await page.getByRole('button', { name: 'Remove 4…', exact: true }).click()
      await page.locator('details').filter({ hasText: 'Kept ·' }).evaluate((el) => (el.open = true))
      await scrollTo(page, 'Runtime storage')
    },
  }),
  S('maintenance-storage-builder', '/settings#nodes', 'System: the image builder\'s cache, listed and asked for', {
    over: {
      'POST /api/maintenance/storage': {
        scheduled: { every_secs: 86400, next_ms: 4 * 3_600_000, last: null },
        scheduled_line: 'automatic sweep: none since the node started; next in 4h, every 1d',
        applied: false,
        items: [
          { kind: 'volume', name: 'tracon-ws-s-8c1f0e2a', remove: true, reason: 'session s-8c1f0e2a archived 9 days ago' },
          {
            kind: 'builder',
            name: 'container builder (buildkit)',
            remove: true,
            size: 63_400_000_000,
            reason:
              "63.4 GB on this Mac's disk; container's one builder, shared with your own `container build` and anything else on this Mac that builds; deleted while stopped; the next build makes it again with an empty cache, which drops the cache of your own builds too",
          },
        ],
      },
    },
    act: async (page) => {
      await page.getByLabel(/Include the image builder/).check()
      await click(page, 'Find reclaimable storage')
      await page.waitForTimeout(200)
      await scrollTo(page, 'Runtime storage')
    },
  }),
  S('maintenance-external-stopped', '/settings#nodes', 'Access: external broker access stopped on one channel', {
    over: {
      '/api/channels': CHANNELS.map((c) => (c.name === 'work' ? { ...c, bindings: { ...c.bindings, external_stopped: true } } : c)),
    },
    act: async (page) => {
      await page.locator('.ext').first().getByRole('button', { name: 'Stop broker access' }).click()
      await scrollTo(page, 'Your own harness')
    },
    full: false,
  }),

  // --- Cross-cutting ---------------------------------------------------------
  S('remote', '/settings#nodes', 'Reached remotely: banners and disabled controls', {
    note: 'Not loopback: the remote banner (changes confirmed with a passkey), the controls that stay at the node, the remote-admin note.',
    over: {
      '/api/nodes': [selfNode({ loopback: false }), peerNode(), goneNode()],
      '/api/admin/access': { authenticated: true, token_configured: true, local: false },
      '/api/admin/maintenance': { ...MAINTENANCE, local: false },
    },
  }),
  S('awake-held', '/settings', 'Rail: keeping the machine awake, slept recently', {
    since: '#379',
    note: 'The rail foot\'s node light, its tone set by the work. "keeping awake: <reason>" and "slept N min, woke N ago" are in its tooltip (a title attribute), which a screenshot cannot show. asleep_ms is a duration sent as a string here: the runner stamps every small *_ms number as an offset from now.',
    over: { '/api/awake': { held: true, reason: '2 sessions working on personal and work', method: 'logind', error: null, last_suspend: { woke_ms: -900000, asleep_ms: '2520000' } } },
    sizes: ['desktop'],
    full: false,
  }),
  S('awake-error', '/settings', 'Rail: cannot keep the machine awake', {
    since: '#379',
    note: 'The rail foot\'s node light looks as it would otherwise: "cannot keep this machine awake: …" is in its tooltip (a title attribute) only, which a screenshot cannot show.',
    over: { '/api/awake': { held: false, reason: null, method: null, error: 'systemd-inhibit: Failed to inhibit: Access denied (org.freedesktop.login1.inhibit-block-sleep)', last_suspend: null } },
    sizes: ['desktop'],
    full: false,
  }),
]
