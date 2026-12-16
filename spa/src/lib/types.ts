// Mirrors the node's serde output. Field names must match exactly; the node is
// the source of truth and the interface renders what it is given.

import type { ReviewThread } from './reviewThreads'

/** One runtime a node offers a session. */
export interface OfferedRuntime {
  runtime: string
  tier: string
  default: boolean
  /** The memory a session's sandbox gets there, when the node holds it to a figure. Absent from older builds. */
  memory_bytes?: number | null
  /** The CPUs and disk a session gets, and how many run at once; absent where the node sets none. */
  cpu?: number | null
  disk_bytes?: number | null
  max_sessions?: number | null
  /** Whether a session can start there now, and why not; absent (unknown) from older builds. */
  ready?: boolean | null
  not_ready?: string | null
  /** A DigitalOcean sandbox is sized to what the repository needs. */
  sized_to_fit?: boolean
  /** False or absent: an older build that said no limits, so they are unknown. */
  limits?: boolean
}

/** What a repository's `[[repo]]` entry says its sessions need (`GET /api/repos/needs`). */
export interface RepoNeeds {
  memory_bytes: number | null
  cpu: number | null
}

export interface NodeInfo {
  id: string
  name: string
  /** `off`: `[runtime] local_sessions = false`, so the node sets up no runtime of its own. */
  state: 'ready' | 'refused' | 'unknown' | 'off'
  failed_check: string | null
  failed_detail: string | null
  /** What fixes the failed check, for this node's runtime and error. Absent from older builds. */
  remedy?: string | null
  /** The configured harness, as older builds report their only one. */
  harness: { id: string; pinned: string; found: string | null; mismatch: boolean }
  /** Every harness the node runs. Absent from older builds; see `nodeHarnesses`. */
  harnesses?: HarnessState[]
  models: ModelOption[]
  checked_at_ms: number | null
  /** The node that served this interface. */
  is_self: boolean
  /** False once the hub has not heard from a peer within the presence window. */
  reachable: boolean
  last_seen_ms: number | null
  /**
   * How far behind a peer's outbox is, as its last hello said (#1471):
   * frames queued, how long the oldest had waited, the hello's time, and
   * whether that is past two minutes. Absent for this node and for a peer
   * on an older build.
   */
  outbox?: { depth: number; oldest_age_ms: number; at_ms: number; behind: boolean }
  x25519_pub?: string | null
  /** The node's provider summary, carried in its hello. Absent from older builds. */
  providers?: ProviderInfo[] | null
  /** The runtimes a start's `execute_on` may name here; `default` is what the node picks for
   * one that names none. Empty or absent from older builds, which take no `execute_on`. */
  runtimes?: OfferedRuntime[]
  /**
   * Whether *this client* reached the node over loopback, and so may change
   * what the node is rather than only what it does. Only ever set on the
   * serving node's own row, by the request that asked.
   */
  loopback?: boolean
  /**
   * Whether the node is setting its boundary up by itself (as it does when it
   * starts): a refusal meanwhile is what that setup is fixing. Only on the
   * serving node's row, and absent from older builds.
   */
  reconciling?: boolean
  /**
   * The node's own boundary setup when its last attempt failed; null when it
   * did not. Only on the serving node's row, and absent from older builds.
   */
  setup?: SetupFailure | null
  /**
   * Why the node's last model probe failed, and when; null once one answers.
   * Only on the serving node's row, and absent from older builds.
   */
  models_probe_failure?: ProbeFailure | null
  /** The channel this node prefers the composer to start on; only on the serving node's row. */
  default_channel?: string | null
  /** How the ledger names priorities; only on the serving node's row, absent from older builds. */
  work?: WorkPriorities
  /** The release the node runs. Absent from older builds. */
  application_version?: string | null
  /**
   * The commit the node was built from when that is not the release itself;
   * null for a release. Only on the serving node's row, and absent from older builds.
   */
  application_build?: string | null
  /**
   * The build of the interface the node embeds: empty for a release bundle,
   * null when the bundle carries no id. Only on the serving node's row.
   */
  interface_build?: string | null
  /**
   * The policy version this node runs, and the one its build ships. Only on
   * the serving node's row, and absent from older builds.
   */
  policy?: { running: number; trusted: boolean; shipped: number }
}

/** A model probe that failed: why, and when. */
export interface SetupFailure {
  error: string
  /** Setups in a row that failed. */
  failures: number
  /** When the node tries again by itself; null when it will not. */
  retry_at_ms: number | null
  /** The node has failed as often as it retries, or for want of disk, and stopped. */
  stopped: boolean
  /** The last setup failed because the disk is full, so the node does not retry it unchanged. */
  disk_full?: boolean
}

export interface ProbeFailure {
  error: string
  at_ms: number
}

export interface ModelOption {
  value: string
  name: string
  /** The harnesses this model's credential runs on. Absent where the node could not say. */
  harnesses?: string[]
  /** Where a provider holds sign-ins to more than one account: the channels
      whose own sign-in lists this model. Absent or empty: unrestricted. */
  channels?: string[]
}

/** One harness a node runs: its pinned and probed versions and its image. */
export interface HarnessState {
  id: string
  pinned: string
  found: string | null
  mismatch: boolean
  /** The configured `[harness] id`, which breaks the tie for a model either harness runs. */
  default: boolean
  image?: string | null
  image_state: 'current' | 'stale' | 'missing' | 'unknown'
}

export type LoginCompletion = 'local_callback' | 'paste' | 'device_code'

export interface ProviderConnectResult {
  url: string
  completion: LoginCompletion
  completion_note: string | null
  device_code?: string | null
}

/** One model provider on the serving node, from `/api/providers` and the `providers` stream event. */
export interface ProviderInfo {
  name: string
  /** `needs_reconnect`: the sign-in it is described by can no longer be renewed. */
  state: 'connected' | 'pending' | 'failed' | 'disconnected' | 'needs_reconnect'
  kind: 'api_key' | 'oauth' | null
  /** Whether the harness has a login flow for it; otherwise it takes an API key. */
  can_login: boolean
  /** Whether the node takes Sign in again for one of its sign-ins from a
      peer's interface. Absent from an older node: its own UI does it. */
  sign_in_again?: boolean
  /** Whether node.toml names it, rather than only the node's built-in
      defaults. Absent from a node older than this field. */
  declared?: boolean
  /** Private to the serving node; peer summaries deliberately omit completion details. */
  url?: string | null
  completion?: LoginCompletion | null
  completion_note?: string | null
  device_code?: string | null
  error?: string | null
  identity: string | null
  expires_ms: number | null
  channels: string[]
  updated_ms: number | null
  /** The other nodes holding a shared copy of this sign-in, by id. Private
      to the serving node, and absent from older builds. */
  shared_with?: string[]
  /** Each sign-in the provider holds on the node, one per set of channels,
      the one the top-level fields describe first. Absent from older builds,
      which hold one. */
  sign_ins?: ProviderSignIn[]
}

/** One of a provider's sign-ins on a node. */
export interface ProviderSignIn {
  /** The credential it is held under: what a disconnect or a change of
      channels names. Empty for the one sign-in an older node describes. */
  credential: string
  /** `needs_reconnect` (or `failed`): it can no longer be renewed, and only
      signing in again replaces it. */
  state: 'connected' | 'needs_reconnect' | 'failed'
  kind: 'api_key' | 'oauth' | null
  identity: string | null
  expires_ms: number | null
  /** The channels it serves on the node. */
  channels: string[]
  /** The channels it is bound to, which can include one a sign-in made on
      the node serves instead of this shared copy. */
  bound: string[]
  /** Private to the serving node. */
  error?: string | null
  shared_with?: string[]
  /** For a subscription sign-in: how many times it has been renewed. Absent
      from older builds, as is everything below. */
  version?: number
  /** What the node says about renewing the shared sign-ins it holds: set to
      renew first (`[mesh] renew_credentials`), or always on (Kubernetes). */
  renews?: 'configured' | 'always_on' | null
  /** The node that renews this shared sign-in first, as the node works it
      out; null when none does and every holder waits for the hub's claim. */
  renewer?: string | null
  /** What the node is waiting on: another holder to renew (`waiting`), or a
      peer's current copy of one it could not renew (`recovering`). */
  renewal?: { state: 'waiting' | 'recovering'; renewer: string | null; since_ms: number } | null
  /** Who made the last renewal of this copy, and when. */
  last_renewed?: { by: string; at_ms: number | null; version: number } | null
  /** Private to the serving node: the last renewal there that failed. */
  last_failure?: { reason: string; at_ms: number } | null
  /** The node whose sign-in this copy is. Private to the serving node, and
      absent from older builds. */
  origin?: string | null
}

/** What a session waiting for a new sign-in to its provider waits on. */
/** A session's repository setup being rebuilt at the operator's word, to
 * carry it on in the new setup (`GET /api/sessions/{id}`). */
export interface SetupRebuild {
  session_id: string
  /** `image`, `prepare` or `restart`. */
  step: string
  started_ms: number
  step_started_ms: number
}

export interface SignInWait {
  provider: string
  credential: string
  /** The node holding the sign-in: where to sign in again. */
  node_id: string
  since_ms: number
  /** When it ends if no sign-in arrives; null waits for as long as it takes. */
  deadline_ms: number | null
}

/** What the broker will say about a credential: bindings and key names, never a value. */
export interface CredentialSummary {
  name: string
  kind: string
  provider: string | null
  channels: string[]
  nodes: string[]
  /** Repository paths, or `group/**` prefixes, whose default-branch preparation may borrow it. */
  repos?: string[]
  /** The configured `[[repo]]` entries `repos` names now, by path. */
  covers?: string[]
  identity: string | null
  expires_ms: number | null
  env_keys: string[]
}

/** Whether this node holds its machine awake, from `/api/awake` and the `awake` stream event. */
export interface AwakeState {
  held: boolean
  reason: string | null
  /** `logind` or `caffeinate`; null where the host offers neither. */
  method: string | null
  error: string | null
  last_suspend: { woke_ms: number; asleep_ms: number } | null
}

/** What a restart of this node would change and the one waiting, from `/api/restart` and the `restart` stream event. */
export interface RestartStatus {
  /** Null on a node that did not record the file it started from. */
  config: {
    boot_hash: string
    /** The file now: what a restart request names as `expected_hash`. */
    hash: string
    /** Restart-only keys that differ from what the node started with. */
    keys: string[]
    /** The file does not load now (does not parse, or fails a start's checks). */
    unparseable: boolean
  } | null
  restart: { available: boolean; mechanism: string | null; reason: string | null }
  plan: {
    mode: RestartMode
    requested_ms: number
    deadline_ms: number
    state: 'draining' | 'restarting'
    expected_hash: string
  } | null
  /** What `when_idle` waits on: turns, running checks, review submissions whose checks have not all run,
      and running plugin instances as `plugin/channel` (`plugins`, absent from an older node). */
  busy: { turns: string[]; checks: number; reviews: number; plugins?: string[] }
  /** Live sessions a restart ends. */
  closing: { id: string; channel: string; repo_path: string; branch: string; state: string; turn_active: boolean }[]
  last_error: string | null
}

export type RestartMode = 'when_idle' | 'now'

/** Hub reachability, from `/api/mesh` and the `mesh` stream event. */
export interface MeshState {
  hub: { state: 'disabled' } | { state: 'connected' } | { state: 'unreachable'; since_ms: number }
  hub_url: string | null
  node_id: string
  fingerprint: string | null
  last_ok_ms: number | null
  queued: number
  delivered_since_reconnect: number
  undecryptable: number
  /** Of those, the frames still parked, waiting for the key that opens them. */
  held: number
  last_error: string | null
  last_refusal: string | null
}

/** An opt-in aggregate retained by a hub that holds this channel's key. */
export interface HubRollup {
  node_id: string
  seq: number
  captured_ms: number
  received_ms: number
  complete: boolean
  freshness: 'current' | 'stale'
  session_counts: Record<string, number>
  queued_permissions: number
  queued_reviews: number
  work_items: number
  documents: number
  memories: number
}

export interface HubRollups {
  channel: string
  state: 'current_complete' | 'partial' | 'stale'
  summaries: HubRollup[]
  coverage: {
    expected_nodes: string[]
    missing_nodes: string[]
    stale_nodes: string[]
    partial_nodes: string[]
    current_complete: boolean
  }
}

export interface TransferFile {
  path: string
  mode: number
  content_b64: string
}

/** A signed portable continuity package. Importing remains a separate explicit action. */
export interface CandidateTransfer {
  payload: {
    version: number
    candidate_id: string
    channel: string
    origin_node: string
    target_node: string | null
    created_ms: number
    candidate: unknown
    evidence: unknown
    files: TransferFile[]
    context: { documents: unknown[]; memories: unknown[]; note: string }
    /** Version 2: the branch's commits and where they came from. */
    git?: unknown
    /** Version 2: the session a move takes the work from. */
    source?: unknown
  }
  sha256: string
  signature: string
}

export interface TransferStage {
  id: string
  candidate_id: string
  channel: string
  origin_node: string
  target_node: string | null
  files: number
  documents: number
  memories: number
  confirmation_required: boolean
}

export interface TransferInboxItem {
  id: string
  candidate_id: string
  channel: string
  origin_node: string
  target_node: string | null
  created_ms: number
  files: number
  documents: number
  memories: number
  note: string
  import_state: 'preparing' | 'imported' | 'failed' | null
  session_id: string | null
}

export interface TransferImport {
  transfer_id: string
  workspace_id: string
  session: Session
  /** Whether the branch arrived with its commits (a version 2 package). */
  history?: boolean
  branch?: string
  /** For a move: the session it took over, and whether that one is closed yet. */
  source_session?: string | null
  continued_from?: string | null
  work_item_id?: string | null
  project_id?: string | null
  source_close?: 'closed' | 'not_closed' | 'queued' | 'not_sent' | null
  /** For a fork: the session it was forked from, and whether that one has
   * recorded the fork yet. */
  forked_from?: string | null
  source_notice?: 'recorded' | 'queued' | 'not_sent' | null
  source_session_changed: boolean
}

/** `POST /api/sessions/{id}/fork`. */
export interface ForkRequest {
  /** Absent or this node: the fork starts here. */
  destination_node?: string
  /** One runtime the destination offers; absent lets its placement rules decide. */
  execute_on?: string
  branch?: string
  note?: string
  documents?: string[]
  memories?: string[]
  model?: string
  budget_tokens?: number
  work_item_id?: string
  new_item?: { title: string; body?: string }
  /** A fork on another node is sent the source's whole log and transcript too (capped, redacted). */
  send_transcript?: boolean
}

export type ForkResult =
  | {
      delivery: 'local'
      destination_node: string
      session: Session
      forked_from: string
      head_sha: string
      branch: string
      workspace_id: string
      work_item_id: string | null
    }
  | {
      delivery: 'mesh_queued'
      destination_node: string
      transfer_id: string
      forked_from: string
      head_sha: string
      branch: string
      pieces: number
      note: string
    }

export interface Invite {
  code: string
  display_code: string
  url: string
  qr_svg: string | null
  channels: string[]
  expires_at: number
  state: 'waiting' | 'received' | 'admitted'
  received: {
    node_id: string
    x25519_pub: string
    name: string
    contract: number
    facts: string
    binding_sig: string
  } | null
  received_fingerprint: string | null
  own_fingerprint: string | null
}

export type SessionState =
  | 'starting'
  | 'running'
  | 'paused'
  | 'waiting_on_you'
  | 'waiting_on_check'
  | 'queued_for_check'
  | 'suspended'
  | 'closed'
  | 'killed_budget'
  | 'failed'

/** A sender whose `session_message` a session refuses (`/api/sessions/{id}/mutes`). */
export interface SenderMute {
  /** `session:<id>`, or `external` for the harnesses the operator runs. */
  sender: string
  label: string | null
  muted_ms: number
}

export interface Session {
  id: string
  node_id: string
  /** The runtime that executes it (`podman`, `apple`, `kubernetes`, `digitalocean`) and its
   * tier (`container`, `microvm`), once placement resolved. Absent before that and on older rows. */
  runs_on?: string | null
  runs_on_tier?: string | null
  /** What started it: `operator`, `schedule`, `session`, `follow_up`. Absent on older rows: the operator. */
  started_by?: string | null
  /** Put away while it waited on you: what it waits on. */
  held_on?: { tool: string; id: string; about?: string }[] | null
  channel: string
  work_item_id: string | null
  repo_path: string
  /** An external session's host worktree. For any other, the node's last
   * export of its workspace (for a review, a diff or a publication), which
   * can be hours old: never where its work is. See `FilesSync`. */
  worktree_path: string | null
  branch: string
  harness_id: string
  /** What the node expected of the harness: the version it is pinned to. */
  harness_version: string
  /** What the harness reported at the handshake, and the protocol revision
   * this session negotiated. Null until it starts, and on older rows. */
  harness_agent: string | null
  harness_found: string | null
  harness_protocol: string | null
  /** An external agent's `Mcp-Session-Id`; null for a managed session and
   * for a client that echoes none. */
  harness_session_id?: string | null
  model: string
  phase: 'plan' | 'execute' | 'review' | 'coordinator'
  policy_version: number | null
  /** Review sessions: the review this session was spawned to read. */
  review_id: string | null
  budget_tokens: number
  tokens_used: number
  /** What the open turn has spent so far through the gateway, cache reads
   * left out; 0 between turns. Not in `tokens_used` until the turn settles,
   * so what was spent is the sum: `spent()` in `budget.ts`. Absent from an
   * older node. */
  open_turn_tokens?: number
  cost_usd: number | null
  context_used: number | null
  context_size: number | null
  state: SessionState
  end_reason: string | null
  last_error: string | null
  turn_active: number
  draft: string | null
  created_ms: number
  updated_ms: number
  /** Put away: kept in full, just not listed on the home. */
  archived_ms?: number | null
  /** Archived as legacy: this session's harness is one the node no longer
   * has, so it is read-only for good. The row keeps `harness_id` and
   * `harness_version` so the transcript stays interpretable. */
  legacy_ms?: number | null
  /** Lineage, when this session was made from another one. */
  parent_session?: string | null
  continued_from?: string | null
  /** The session this one is a fork of: started on a branch of its own from
   * that session's, which carried on. Not lineage; that session's forks are
   * the sessions naming it here. */
  forked_from?: string | null
  /** The launch manifest this session was staged from. Written once, at
   * launch: a later revision is for the next session, not this one. */
  manifest_digest?: string | null
  /** The id the create that made this session was sent with, if any. */
  request_id?: string | null
}

/** What one saved context is, as its `save.json` says. */
export interface SavedContextManifest {
  index: number
  name: string
  /** `compaction` or `restart`. */
  before: string
  trigger?: string
  harness: string
  harness_session_id: string
  created_ms: number
  through_seq: number
  conversation_bytes: number
  synced: boolean
  transcripts: { path: string; bytes: number }[]
  scratchpad: { path: string; bytes: number }[]
}

/** A saved context read back: the conversation, and the files it holds. */
export interface SavedContext {
  manifest: SavedContextManifest
  conversation: string
  files: { path: string; bytes: number }[]
}

export interface Event {
  seq: number
  node_id: string
  session_id: string
  kind: string
  ref_id: string | null
  payload: Record<string, unknown>
  at_ms: number
  mono_ms: number
}

/** What the session holding a request was started to do, joined on by the node.
 *  Every field is optional: a mirrored request can arrive before its session. */
export interface PermissionIntent {
  channel: string | null
  phase: string | null
  branch: string | null
  work_item_id: string | null
  work_item_title: string | null
  /** The state of the session that raised it; a request whose session ended
   *  can no longer reach a running harness, whatever is answered. */
  session_state: SessionState | null
}

export interface Permission {
  id: string
  session_id: string | null
  node_id: string
  title: string
  kind: string | null
  raw_input: string | null
  options: string
  state: 'new' | 'answered' | 'expired'
  created_ms: number
  expires_ms: number
  /** Absent on a row from a node that predates the join. */
  intent?: PermissionIntent | null
}

export interface OperatorQuestion {
  id: string
  session_id: string | null
  channel: string
  node_id: string
  prompt: string
  choices_json: string
  request_key?: string | null
  state: 'unanswered' | 'answered' | 'cancelled'
  answer_json: string | null
  created_ms: number
  answered_ms: number | null
  /** Set here, never by a node: the peer this was read from, when it is in
      that peer's own list and not mirrored to this node. Answered and
      cancelled on that peer, with the operator's word. */
  held_by?: string
}

export interface OperatorIssue {
  id: string
  session_id: string | null
  channel: string
  title: string
  body: string
  attachments_json: string
  state: 'draft' | 'publishing' | 'published' | 'uncertain' | 'discarded'
  published_url: string | null
  published_number?: number | null
  publish_error: string | null
  created_ms: number
  approved_ms: number | null
  decided_ms?: number | null
  discard_reason?: string | null
  node_id?: string | null
  /** Set here, never by a node: the peer this draft was read from, which
      publishes, discards and reconciles it, with the operator's word. */
  held_by?: string
}

export interface Review {
  id: string
  session_id: string | null
  /** The submitting external agent's label, when it gave one. */
  lane?: string | null
  node_id: string
  channel: string
  kind: string
  title: string
  body: string
  edited_title: string | null
  edited_body: string | null
  provider: string
  target: string
  diff: string
  files: string
  head_sha: string
  base_ref: string
  added: number
  removed: number
  state: 'new' | 'claimed' | 'revising' | 'publishing' | 'approved' | 'acknowledged' | 'rejected' | 'gone'
  verdict_reason: string | null
  publish_result: string | null
  claimed_ms: number | null
  created_ms: number
  /** The deterministic checks that passed at submit, as JSON. */
  checks_json: string | null
  /** The fresh session the node spawned to read this review, if any. */
  review_session_id: string | null
  /** That session's verdict, as JSON: `{verdict, summary, findings, model}`. */
  ai_verdict_json: string | null
  /** A diff the operator edited by hand, carried back with the notes. */
  revision_patch?: string | null
  /** Why the latest approval failed to publish. Absent unless it did. */
  publication_failed?: string | null
  /** The reviews it publishes after, by id. Absent when it names none. */
  after?: string[]
}

/** One review a review publishes after, as the node reads where it stands. */
export interface ReviewDependency {
  review_id: string
  /** Its title as it publishes; null when the node holds no such review. */
  title: string | null
  state: string
  /** `merged`, `published`, `waiting on merge`, `waiting on review`, `rejected`… */
  says: string
  satisfied: boolean
}

export interface ReviewDependencies {
  after: ReviewDependency[]
  /** The reviews that publish after this one. */
  before: { review_id: string; title: string | null; state: string | null }[]
  /** Reviews from the other sessions the same coordinator started (#1289). */
  with?: ReviewGoesWith | null
}

export interface ReviewGoesWith {
  coordinator: { session_id: string; label: string | null }
  reviews: {
    review_id: string
    title: string
    state: string
    session_id: string | null
    node_id: string
    /** The repository its change is opened on. */
    project: string | null
    created_ms: number
    /** `publishes before this one`, `publishes after this one`, `publishes after <title>`, or null. */
    order: string | null
  }[]
}

export interface ReviewContext {
  path: string
  start_line: number
  end_line: number
  text: string
}

/** Immutable review evidence, distinct from the mutable review card. */
export interface CandidateEvidence {
  candidate: {
    id: string
    head_sha: string
    tree_sha: string | null
    channel: string
    owner_session_id: string | null
    source_kind: string
    captured_ms: number
    capture_json: string
  }
  checks: CandidateCheckRun[]
  revisions: {
    id: string
    review_id: string
    candidate_id: string
    title: string
    body: string
    diff: string
    files: string
    head_sha: string
    context_json: string
    requirements_work_item_id: string | null
    requirements_title: string | null
    requirements_body: string | null
    requirements_hash: string | null
    created_ms: number
  }[]
  decisions: {
    id: string
    review_id: string
    revision_id: string
    decision: string
    source: 'operator' | 'authority' | 'legacy_unknown'
    reason: string | null
    title: string | null
    body: string | null
    patch: string | null
    decided_ms: number
  }[]
  demonstrations: {
    id: string
    candidate_id: string
    channel: string
    document_id: string
    document_slug: string
    document_hash: string
    label: string
    created_ms: number
    /** The document has been edited or deleted since this was attached. */
    stale: boolean
  }[]
}

export interface CandidateCheckRun {
  id: string
  candidate_id: string | null
  session_id: string | null
  /** The operator-configured command that ran; null on a pre-migration row. */
  command: string | null
  definition_json: string
  definition_hash: string | null
  execution_image: string | null
  inputs_json: string | null
  reuse_key: string | null
  outcome: 'running' | 'passed' | 'failed' | 'not_runnable' | 'not_run' | 'interrupted' | 'cancelled' | 'reused'
  source_outcome: string | null
  exit_code: number | null
  log: string
  duration_ms: number | null
  started_ms: number
  finished_ms: number | null
  rerun_of: string | null
  reused_from_id: string | null
  metadata_json: string
}

/** One file changed between two revisions; null counts for a binary file. */
export interface FileChange {
  path: string
  added: number | null
  removed: number | null
}

/** Feedback given on a revision, and what the revision after it changed. */
export interface FeedbackResponse {
  revision_id: string
  decision: string
  source: string
  reason: string | null
  sent_edit: boolean
  decided_ms: number
  answered_by: string | null
  files: FileChange[] | null
}

/** The last revision a verdict was given on, against the one on the screen. */
export interface SinceReviewed {
  revision_id: string
  head_sha: string
  created_ms: number
  diff: string | null
  files: FileChange[] | null
  unavailable: string | null
  responses: FeedbackResponse[]
}

export interface ReviewDetails {
  review: Review
  /**
   * Why no review session is reading it, as the node last found when it
   * tried. Null when one started, or for a mirrored review; absent from a
   * node that predates it.
   */
  review_session_reason?: string | null
  /**
   * Whether this node is starting a review session it has not recorded on
   * the review yet, as while an external review's files are being kept.
   * Absent from a node that predates it.
   */
  review_session_starting?: boolean
  /**
   * What became of the reviewer of the latest revision, and how one starts
   * here. Null for a mirrored review; absent from a node that predates it.
   */
  reviewer?: ReviewerView | null
  /**
   * What this screen is showing. A verdict names it, and the node refuses one
   * that names a revision the review has moved past — the commit alone cannot
   * say, because a resubmission may carry the same one with different
   * requirements or prose. Null for a narrative report, and for a legacy row
   * that has no revision recorded.
   */
  revision: ReviewRevisionRef | null
  /**
   * What approving this revision sends to the forge besides its commits, as
   * the agent asked. Absent from a node that predates it.
   */
  intent?: ReviewIntent | null
  /**
   * The node that owns a review mirrored here. Its worktree, candidate and
   * checks stay there, so `stale` and `evidence` are empty and
   * `intent` is null; a verdict is forwarded to it. Null for a local review.
   */
  remote_owner?: string | null
  /**
   * For a mirrored review, whether its owner's detail was read: `fetched`
   * fills `stale`, `evidence` and `intent` from the owner;
   * `moved` and `unreachable` leave them empty, with the reason.
   */
  owner_detail?: OwnerDetail | null
  /**
   * Whether a description an approval sends goes out behind an opener the
   * operator writes, the agent's text collapsed beneath it
   * (`[review] generated_details` on the node that owns the review). Absent
   * from a node that predates it.
   */
  generated_details?: boolean
  stale: string[]
  /** Pinned to the revision at submit time; never the live work item. */
  requirements: PinnedRequirements | null
  surrounding_code: ReviewContext[]
  evidence: CandidateEvidence | null
  legacy_check_events: CandidateCheckRun[]
  /** What the agent showed of its work. Absent from a node that predates it. */
  shown_work?: ShownWork[]
  /** What changed since the operator last decided; null on a first revision. */
  since_reviewed?: SinceReviewed | null
  /**
   * The operator's review threads, each read on the latest revision. A
   * mirrored review's are its owner's (empty when the owner was not read).
   * Absent from a node that predates them.
   */
  threads?: ReviewThread[]
  /**
   * What it publishes after, each with where it stands, and what publishes
   * after it (`submit_review`'s `after`). Absent from a node that predates it.
   */
  dependencies?: ReviewDependencies | null
  /**
   * Who the commits are by, against the forge account approval publishes as.
   * Null when that account's identity could not be resolved, or for a
   * mirrored review; absent from a node that predates it.
   */
  authorship?: ReviewAuthorship | null
  /**
   * Whether this node could publish it and how the latest attempt ended.
   * Null for a mirrored review (only the owner holds the credential and the
   * journal); absent from a node that predates it.
   */
  publication?: ReviewPublication | null
  /**
   * Where the latest published request stands on the forge, as the owner
   * following it last saw. Null before its first look; absent from a node
   * that predates it.
   */
  forge_state?: ForgeState | null
  /** Following up failed checks on its change; absent from a node that predates it. */
  follow_up?: FollowUp | null
  /**
   * Whether the change it updates is a draft and why. Null with no change on
   * the forge; absent from a node that predates it.
   */
  change_draft?: ChangeDraft | null
  /**
   * For a review that pushes straight to its base: what protects the base,
   * read from the forge as the page opened. Null otherwise; absent from a
   * node that predates it.
   */
  protection?: BaseProtection | null
}

export interface ForgeIdentity {
  name: string
  email: string
  login: string
  forge: string
}

export interface ReviewAuthorship {
  identity: ForgeIdentity
  /** Commits not authored and committed as `identity`. Never rewritten for you. */
  misattributed: { sha: string; author: string; author_email: string; committer_email: string }[]
  note: string
}

/** Where a published request stands on the forge, as following it last saw. */
export interface ForgeState {
  state: 'open' | 'merged' | 'closed'
  draft: boolean
  /** The change's head as the forge last had it; absent from an older node. */
  head_sha?: string | null
  /** Whether it conflicts with its base; null while the forge has not said. */
  conflicts?: boolean | null
  /** Following is paused on this forge host by its rate limit, until then. */
  paused_until_ms?: number | null
  /** The revision the node published; a check's result is its only while `head_sha` is this. */
  published_sha?: string | null
  /** Each check on the head, as `passed`, `failed` or `pending`. */
  checks?: Record<string, string> | null
}

/** The node following up failed checks on a review's change (`follow_up` on the channel). */
export interface FollowUp {
  /** The channel has the node follow up failed checks. */
  on: boolean
  max: number
  count: number
  /** The session the last follow-up went to. */
  session_id: string | null
  last_sha: string | null
  last_ms: number | null
  /** When the cap was reached. */
  capped_ms: number | null
  /** When the operator stopped it on this change. */
  stopped_ms: number | null
}

/**
 * Whether the change a review updates is a draft, as its node last knew it,
 * and why. `draft` is null before anything marked it or the forge was read.
 */
export interface ChangeDraft {
  number: number
  url: string
  state: 'open' | 'merged' | 'closed'
  draft: boolean | null
  /** What the draft waits on: a revision checking, who marked it and why. */
  why: string | null
  /** Who marked it last: agent, reviewer, operator or node. */
  by: string | null
  /** A revision whose checks are running, before it is saved to the review. */
  in_flight: { revision: number; started_ms: number } | null
}

export interface ReviewPublication {
  readiness: PublicationReadiness
  latest: PublicationView | null
}

/**
 * What the node can tell without asking the forge. `ready` means a token is
 * bound to this channel here, never that it may push: only the forge knows.
 */
export interface PublicationReadiness {
  ready: boolean
  provider?: string
  credential?: string
  project?: string
  problem?: string | null
  note?: string
  /** Where the missing binding is fixed. */
  settings: string
}

export type PublicationOutcome = 'not_attempted' | 'in_progress' | 'failed' | 'uncertain' | 'published'

export interface PublicationView {
  id: string
  outcome: PublicationOutcome
  note: string | null
  url: string | null
  attempts: number
  updated_ms: number
  provider: string
  project: string
  branch: string
  /** What to do about it, in a sentence. Empty when there is nothing to do. */
  remedy: string
  /** A retry of exactly what was approved is allowed now. */
  recoverable: boolean
  /** Why it is not, when the outcome would otherwise allow one. */
  refusal: string | null
  /** The step the latest attempt is on, or stopped at; absent on an older node. */
  step?: PublicationStep | null
  step_started_ms?: number | null
  /** The steps the latest attempt planned, in order. */
  steps?: PublicationStep[]
}

/**
 * One step of a publication attempt, as the node names it. The words for
 * each are the interface's own (`lib/publicationSteps`).
 */
export type PublicationStep =
  | 'verifying'
  | 'preparing_commit'
  | 'inspecting_forge'
  | 'pushing'
  | 'confirming_push'
  | 'opening_change'
  | 'updating_change'
  | 'marking_ready'
  | 'commenting'
  | 'published'

/** Where a publication attempt stands: a `publication` frame, sent at every step. */
export interface PublicationProgress {
  /** The publication record's id. */
  id: string
  review_id: string
  node_id: string
  provider: string
  branch: string
  outcome: PublicationOutcome
  step: PublicationStep | null
  step_started_ms: number | null
  steps: PublicationStep[]
  /** Why it stopped, when it did. */
  reason: string | null
  /** Where it landed, once published. */
  url: string | null
}

/**
 * Work an agent showed the operator with `show_work`: its own account, not
 * verification. The node vouches only for `head_sha`, `stale` and `checks`.
 */
export interface ShownWork {
  id: string
  channel: string
  session_id: string | null
  lane: string | null
  review_id: string | null
  /** The commit the workspace was at when the work was shown. */
  head_sha: string
  title: string
  /** An account only, the agent's own page, or plain files under a listing. */
  format: 'markdown' | 'html' | 'files'
  markdown: string
  document_id: string | null
  document_slug: string | null
  document_hash: string | null
  files: { path: string; size_bytes: number }[]
  created_ms: number
  /** On a review: the candidate moved past `head_sha`, or the stored files changed. */
  stale: boolean
  stale_reason: string | null
  /** The required checks the node ran on `head_sha`. */
  checks: { command: string | null; outcome: string; source_outcome: string | null }[]
  /**
   * A proposal: layouts or flows put to the operator to choose from, not an
   * account of work done. Absent from nodes before proposals.
   */
  proposal?: boolean
}

/** What an approval shows on the forge. The review's title and body are the
 * operator's summary; a new change without a description is described by them. */
export interface ReviewOutputs {
  description?: { title: string; body: string }
  comment?: string
  draft?: boolean
  /** The message the squashed commit carries. */
  commit?: string
  /**
   * Under `keep`: the operator's message for each of the agent's commits
   * they edited, by the commit's sha. A commit not named ships as written.
   */
  messages?: Record<string, string>
  /** The operator's rename of a new change's branch. */
  branch?: string
}

/** One commit the agent made, listed beside the diff. */
export interface ReviewCommit {
  sha: string
  subject: string
  /** The message after its subject. Absent on a revision listed before it was kept. */
  body?: string
}

/** What the operator has written on a review and not sent yet. */
export interface ReviewDraftFields {
  reason?: string
  title?: string
  body?: string
  describe?: boolean
  descTitle?: string
  descBody?: string
  commenting?: boolean
  comment?: string
  /** The commit message and branch the change ships under. */
  message?: string
  branch?: string
  /** Under `keep`: each commit's message, by sha, where it was edited. */
  messages?: Record<string, string>
  /** The opener written above the generated details, under `[review] generated_details`. */
  opener?: string
}

/** A review draft as the node holds it. */
export interface ReviewDraft {
  review_id: string
  revision_id: string | null
  draft: ReviewDraftFields
  version: number
  updated_ms: number
}

export interface ReviewIntent {
  forge: ReviewOutputs
  /** For an existing change: what its branch held at submit. */
  lease?: string
  /** The push replaces `lease` rather than fast-forwarding it. */
  rewrite?: boolean
  /**
   * The commit the reviewed tree is squashed onto. Absent: the agent's
   * commits are pushed as written.
   */
  squash_onto?: string
  /** The agent's commits beyond the base, oldest first. */
  commits?: ReviewCommit[]
  /**
   * Under squash: the message with which the squash is the agent's head but
   * for its signature, so the head itself ships. Absent when none would.
   */
  as_written?: string
  /**
   * Under squash, when it combines exactly one of the agent's commits: that
   * commit's message, which the squash carries when nobody writes one.
   */
  own_message?: string
  /** Of `commits`, the signed ones a commit made in publication would replace. */
  signed?: string[]
  /** For a push straight to the base: what protected it at submit. */
  protection?: BaseProtection
}

/** What protects a base on the forge, for a review that pushes straight to it. */
export interface BaseProtection {
  /** Each rule found; empty or absent: nothing protects the base. */
  found?: string[]
  /** Why the forge will refuse the push, when a rule says it will. */
  rejects?: string
  /** The lookup failed, and why. */
  unknown?: string
}

export interface ReviewRevisionRef {
  id: string
  head_sha: string
  created_ms: number
}

export interface PinnedRequirements {
  id: string
  title: string
  body: string
  hash: string
}

export interface CheckResult {
  command: string
  ok: boolean
  exit: number | null
  tail: string
  /** A failed check's lines that say what failed, read from its whole output. */
  failures?: string
  ms: number
  /** `could_not_run` when the node could not run the checks at all, `running` while it runs an external candidate's, `none` when the repository has none configured (its `tail` says why). */
  outcome?: string
}

export interface AiFinding {
  path?: string
  line?: number
  severity?: 'blocking' | 'should' | 'nit'
  note: string
}

export interface AiVerdict {
  verdict: 'approve' | 'request_changes'
  /** What it rests on; absent on a verdict given before reviewers said. */
  basis?: 'ran_checks' | 'cited_evidence' | 'diff_only'
  summary: string
  findings: AiFinding[]
  model: string
  session_id: string
  at_ms: number
  /** The revision it read; absent from a verdict recorded before that was kept. */
  revision_id?: string | null
}

/** Whether a submission starts a reviewer on its own, or only the operator does. */
export type ReviewTrigger = 'auto' | 'manual'

/** What a channel's submissions start of a reviewer, defaults included, as the node reads it. */
export interface ReviewTriggers {
  session: ReviewTrigger
  external: ReviewTrigger
  model?: string | null
}

/**
 * The reviewer of a review's latest revision, as the node found it: what it
 * is doing, how one starts on this review, and the revision its verdict is on.
 */
export interface ReviewerView {
  state: 'starting' | 'running' | 'done' | 'failed' | 'none'
  model: string | null
  /** The channel's trigger for where this review came from. */
  trigger: ReviewTrigger
  source: 'session' | 'external'
  /** Whether the channel binds a review model at all. */
  bound: boolean
  /** Why it failed, or why none started. */
  reason: string | null
  /** The latest revision's number, from 1. */
  revision: number | null
  session_id?: string
  session_state?: string
  started_ms?: number
  started_by?: 'submission' | 'operator' | null
  /** The revision the verdict on the card is on, when there is one. */
  verdict_revision?: number | null
}

export function reviewChecks(r: Review): CheckResult[] {
  try {
    return r.checks_json ? (JSON.parse(r.checks_json) as CheckResult[]) : []
  } catch {
    return []
  }
}

/**
 * Why the latest approval of a review failed to publish, while it is back
 * with the operator to retry or reject; null otherwise.
 */
export function publicationFailure(r: Review): string | null {
  if (r.state !== 'new' && r.state !== 'claimed') return null
  return r.publication_failed ?? null
}

export function reviewVerdict(r: Review): AiVerdict | null {
  try {
    return r.ai_verdict_json ? (JSON.parse(r.ai_verdict_json) as AiVerdict) : null
  } catch {
    return null
  }
}

/** One named priority: the ledger stores `value`, and higher runs first. */
export interface PriorityLevel {
  name: string
  value: number
}

/** The node's priority names, highest first; empty means plain numbers. */
export interface WorkPriorities {
  priority_levels: PriorityLevel[]
  default_priority: number
}

/** A repository the node knows on a channel, with how much of the ledger is its. */
export interface Project {
  id: string
  name: string
  remote_url: string | null
  open: number
  total: number
}

/** A work item as the node keeps it; `deps` are the ids it waits on. */
export interface WorkItem {
  id: string
  channel: string
  project_id: string | null
  title: string
  body: string
  state: 'open' | 'closed'
  priority: number
  deps: string[]
  discovered_from: string | null
  discovered_by_session: string | null
  /** The lane of the harness outside the boundary that recorded the item, if one did. */
  discovered_by_lane?: string | null
  /** The plugin that created the item through the node's `work/create`. */
  origin_plugin?: string | null
  /** That plugin's own reference for the item; opaque to the node. */
  origin_ref?: string | null
  phase_plan_slug: string | null
  closed_by_session: string | null
  /** `merge`: the item closes when its change merges. `operator`: it waits
   *  after the merge for the operator to accept it. Absent from older nodes. */
  acceptance?: 'merge' | 'operator'
  /** The change the item's work was last published as. */
  change_url?: string | null
  /** The candidate that change carries: what a merge and an acceptance are of. */
  change_candidate?: string | null
  /** Where the change stands on its forge. */
  change_state?: 'published' | 'merged' | 'closed' | null
  /** The candidate the operator accepted; it counts only while it is `change_candidate`. */
  accepted_candidate?: string | null
  created_ms: number
  updated_ms: number
}

export type Blocker = { kind: 'open'; id: string } | { kind: 'unknown'; id: string } | { kind: 'cycle' }
export type Readiness = { state: 'ready' } | { state: 'blocked'; by: Blocker[] } | { state: 'closed' }

/** The ledger view: the item, its derived readiness, and the session holding it. */
export type WorkView = WorkItem & { readiness: Readiness; session_id: string | null }

/** One allow rule that would cover an action if its arguments were in scope. */
export interface ScopedAllow {
  rule_id: string
  reason: string
  args: Record<string, string[]>
}

/** Commands the bundle auto-approves, as the rule that approves them names them. */
export interface UnattendedCommands {
  rule_id: string
  reason: string
  commands: string[]
  /** The rule names no command: every command runs unattended, short of a denial. */
  any: boolean
}

/** One named action and what the node would answer for it right now. */
export interface ActionStanding {
  name: string
  /** `tool`, `authority` or `capability`. */
  surface: string
  verdict: 'allow' | 'deny' | 'ask'
  rule_id: string | null
  reason: string | null
  /** Present on an `ask`: the narrower allows that would cover it. */
  scoped: ScopedAllow[]
  /** Authority actions only. */
  grants?: AuthorityGrant[]
}

/** How a call to the node's tools was decided. */
export type AuditDecision =
  | 'policy_allowed'
  | 'node_allowed'
  | 'denied'
  | 'refused'
  | 'asked'
  | 'pending'
  | 'approved'
  | 'edited'
  | 'rejected'
  | 'changes_requested'
  | 'expired'
  /** A plugin's card, taken back by that plugin before anyone decided it. */
  | 'withdrawn'

/** One call a session made to the node's tools, from its audit. */
export interface AuditCall {
  at_ms: number
  tool: string
  title?: string
  /** Redacted by the node: credentials by name and by look, long text cut. */
  arguments: unknown
  decision: AuditDecision
  /**
   * `policy`, `grant` or `node`; for a held call, the operator and where they
   * answered from, `nobody` when it expired, `plugin:<name>` when that plugin
   * withdrew its card, or null while it waits.
   */
  decided_by: string | null
  rule?: string | null
  reason?: string | null
  approval_id?: string | null
  /** When the operator decided a held call. */
  decided_ms?: number | null
  /** The approval's own state: `running`, `succeeded`, `failed`, … */
  approval_state?: string
  /** `ok`, `error`, or `held` for a call that waited on the operator. */
  outcome?: string
  error?: string | null
  edited_arguments?: unknown
  note?: string | null
}

/** `/api/sessions/{id}/audit`. */
export interface SessionAudit {
  session_id: string
  node_id: string
  calls: AuditCall[]
}

/**
 * What a session may do, from `/api/sessions/{id}/authority`. Every verdict is
 * produced by the functions that decide the real call, so this is the gate
 * answering about itself rather than a description kept beside it.
 */
export interface SessionAuthority {
  session_id: string
  channel: string
  node: {
    id: string
    name: string | null
    is_self: boolean
    reachable: boolean
    isolation: string | null
    failed_check: string | null
    failed_detail: string | null
  }
  harness: { id: string; expected: string; found: string | null; agent: string | null; protocol: string | null }
  image: { runtime: string; execution: string; manifest_digest: string | null }
  access: {
    credentials: string[]
    egress: string[]
    /** Where the harness works: /work in its sandbox, or an external
     * harness's host worktree. */
    workspace: string
    /** Absent from an older node. */
    workspace_in?: 'sandbox' | 'host'
    /** The volume that holds the node's copy of a sandboxed session's work. */
    node_copy?: string | null
    repo: string
    branch: string
    /** Read-only beside it. Absent from an older node. */
    also_read?: AlsoRead[]
    external_broker: boolean
  }
  limits: {
    budget_tokens: number
    tokens_used: number
    permission_timeout_secs: number
    ceiling: CeilingInfo
  }
  policy: { version: number; trusted: boolean; rules: number }
  actions: ActionStanding[]
  unattended_commands: UnattendedCommands[]
  grants: AuthorityGrant[]
}

/** What a session came to, read from what was recorded. The agent's words
    are only ever `claims`; a claim is backed only by a check the node ran on
    the commit it was made at. */
export interface SessionOutcome {
  session_id: string
  channel: string
  state: string
  end_reason: string | null
  phase: 'plan' | 'execute' | 'review' | 'coordinator'
  /** The document a plan session wrote as its plan; null until it does, and for other phases. */
  plan: { slug: string; hash: string | null } | null
  /** The verdict a review session gave; null until it gives one, and for other phases. */
  verdict: {
    review_id: string
    verdict: 'approve' | 'request_changes'
    summary: string | null
    findings: number
    /** Given on an earlier revision after a later one's reviewer had given its own. */
    superseded: boolean
  } | null
  head_sha: string | null
  changed: {
    reviews: {
      id: string
      kind: string
      title: string
      state: string
      head_sha: string
      added: number
      removed: number
      files: number
      /** The request approving it opened; null until it is published. `state` is the node's last look, null before one. */
      request: { url: string; state: 'open' | 'merged' | 'closed' | null } | null
    }[]
    files: string[]
    added: number
    removed: number
    workspace_changes: number
  }
  verified: OutcomeCheck[]
  claims: OutcomeClaim[]
  needs_decision: { kind: 'permission' | 'question' | 'review' | 'report'; id: string; title: string; since_ms: number }[]
  uncertain: string[]
  cost: {
    tokens_used: number
    budget_tokens: number
    cost_usd: number | null
    gateway_tokens: number
    charged_tokens: number
    unmetered_turns: number
    mismatched_turns: number
  }
  /** For a session another node runs: whether its checks were read from that
   *  node, which runs and keeps them. Null for this node's own; absent from an
   *  older node. */
  owner_checks?: { node_id: string; read: boolean; reason: string | null } | null
}

export interface OutcomeCheck {
  check_id: string
  command: string | null
  outcome: string
  source_outcome: string | null
  head_sha: string | null
  passed: boolean
  failed: boolean
  current: boolean
  finished_ms: number | null
}

export interface OutcomeClaim {
  source: 'review' | 'report' | 'shown_work'
  id: string
  title: string
  text: string
  head_sha: string | null
  backed_by: string[]
  backed: boolean
}

export interface CeilingInfo {
  usage_today: number
  ceiling: number | null
  state: 'under' | 'near' | 'at' | 'none'
  /** Turns today the gateway could not count. They add nothing to
   *  `usage_today`, which is why they are shown next to it. */
  unmetered_turns: number
}

/** The verdict on one turn's two usage sources. */
export type UsageState = 'open' | 'reconciled' | 'mismatch' | 'unmetered' | 'interrupted' | 'unreported'

/** One turn as both sources saw it. `charged_tokens` is what the budget paid:
 *  never less than the gateway counted on the wire. */
export interface TurnUsage {
  turn: number
  gateway_input: number
  gateway_output: number
  gateway_requests: number
  harness_tokens: number | null
  harness_cost_usd: number | null
  charged_tokens: number
  state: UsageState
  started_ms: number
  settled_ms: number | null
  /** Read from a provider's cache: shown, never charged. Absent from an older node. */
  gateway_cache_read?: number
  /** The turn's requests matched to the gateway's by id, and those either side
   *  saw alone. Null when the harness reported nothing per request; absent from
   *  an older node. */
  requests_matched?: number | null
  requests_unmatched?: number | null
}

/** Whether a session that ended or was suspended can be asked again in its
 *  own conversation, and whether its harness compacts on request. */
export interface Askable {
  restorable: boolean
  /** Why it cannot be asked, when it cannot. */
  reason: string | null
  compacts: boolean
  /** What refuses it passes on its own shortly: worth asking again. */
  retry?: boolean
}

export interface SessionUsage {
  /** The last settled turn's verdict, or null before any turn has settled. */
  state: UsageState | null
  gateway_tokens: number
  harness_tokens: number
  charged_tokens: number
  /** Read from a provider's cache: shown, never charged. Absent from an older node. */
  cache_read_tokens?: number
  unmetered_turns: number
  mismatched_turns: number
  /** Summed over the turns matched request by request; null when none were. */
  requests_matched?: number | null
  requests_unmatched?: number | null
  turns: TurnUsage[]
}

/** One usage window of a subscription plan, as its provider last reported it. */
export interface LimitWindow {
  used_percent: number
  window_minutes: number | null
  /** Unix seconds. */
  resets_at: number | null
}

/**
 * The newest limit snapshot a ChatGPT/Codex subscription sent through the
 * gateway: its usage windows, its credits, and on a refusal which limit was
 * reached. The plan's own admin console remains the ledger of record.
 */
export interface CodexLimits {
  channel: string
  provider: string
  limit_id: string
  observed_ms: number
  usage_id: number | null
  primary: LimitWindow | null
  secondary: LimitWindow | null
  credits: { has_credits: boolean | null; unlimited: boolean | null; balance: string | null } | null
  limit_name: string | null
  reached_type: string | null
}

/** A browser this node pushes to, from `/api/push/subscriptions`. */
export interface PushDevice {
  id: string
  user_agent: string | null
  created_ms: number
  last_ok_ms: number | null
  fail_count: number
  /** What the push service said the last time it did not take a push. */
  last_error: string | null
  last_error_ms: number | null
  /** A browser on the node's own machine, which never logs in. */
  local: boolean
  /** Registered by this browser's session. */
  mine: boolean
}

export interface PhaseBinding {
  model?: string
  budget_tokens?: number
  requires_plan?: boolean
  /** Review only: per source, or one value for both. */
  trigger?: ReviewTrigger | Partial<Record<'session' | 'external', ReviewTrigger>>
}

/** Free-form on the wire; these are the keys the node and the interface read. */
export type ExhaustionPolicy = 'pause' | 'fallback' | 'fallback_then_wait'

/** What a session does when its provider is exhausted. */
export interface ExhaustionChoice {
  policy: ExhaustionPolicy
  /** `provider/model`; required by the two fallback policies. */
  fallback?: string
}

/** A session's exhaustion policy and its latest exhaustion, as the node keeps it. */
export interface SessionExhaustion {
  policy: ExhaustionPolicy
  fallback: string | null
  provider: string | null
  model: string | null
  reason: string | null
  reset_ms: number | null
  next_wake_ms: number | null
  boundary_seq: number | null
  /** waiting · falling_back · held, then resumed · continued · operator · abandoned. */
  outcome: string | null
  note: string | null
  continued_by: string | null
}

export interface ChannelBindings {
  phases?: Record<string, PhaseBinding>
  ceiling_tokens_per_day?: number
  exhaustion?: ExhaustionChoice
  [key: string]: unknown
}

/** One decided review in the review history (`GET /api/reviews`). */
/** What the forge says of a published change now, from the node's follow snapshots. */
export interface ReviewStanding {
  /** `open`, `merged` or `closed`. */
  state: string
  draft: boolean
  /** Null when nothing ran. */
  ci: 'passed' | 'failed' | 'pending' | null
  /** `base`: the base branch's CI on the merge commit. */
  ci_on: 'head' | 'base'
  conflicts: boolean
  /** Comments and reviews since the operator last opened it. */
  unread: number
  /** Follow-ups made, while following up is on. */
  follow_ups: number
  looked_ms: number
  /** Why it needs a look; empty when it does not. */
  needs_look: ('ci_failed' | 'comments' | 'conflicts' | 'base_ci_failed')[]
}

/** One row of the review list (`GET /api/reviews`). */
export interface ReviewHistoryRow {
  id: string
  /** The node that holds it: this one, or the peer it is mirrored from. */
  node_id: string
  held_here: boolean
  /** False when its node is a peer not heard from: the row is as last mirrored. */
  reachable?: boolean
  /** When an unreachable holder was last seen. */
  mirrored_ms?: number | null
  channel: string
  /** The submitting session; null for a harness the operator runs. */
  session_id: string | null
  /** The label that harness gave, if any. */
  lane: string | null
  title: string
  provider: string
  project: string | null
  branch: string | null
  /** The branch it publishes to. */
  base: string | null
  state: 'new' | 'claimed' | 'revising' | 'publishing' | 'approved' | 'rejected'
  /** The published change's address, once there is one. */
  publish_result: string | null
  /** Null while it is open. */
  decided_ms: number | null
  created_ms: number
  /** What the list is ordered by: decided, else submitted. */
  at_ms: number
  /** Published rows the node has followed; null otherwise. */
  standing: ReviewStanding | null
}

/** A page of the review list; `next` is the `before` of the page after, or null on the last. */
export interface ReviewHistoryPage {
  reviews: ReviewHistoryRow[]
  next: string | null
}

export interface ChannelInfo {
  name: string
  nodes: string[]
  bindings: ChannelBindings
  /** The review triggers in effect, defaults included; absent from a node that predates them. */
  review_trigger?: ReviewTriggers
  ceiling: CeilingInfo
  /** Set when the channel is archived: it keeps its work and takes no new sessions. */
  archived?: number | null
}

export interface ChannelMetrics {
  channel: string
  since_ms: number
  accepted_changes: number
  rejected_changes: number
  approvals: number
  approvals_per_accepted_change: number | null
  tokens_per_accepted_change: number | null
  tokens: number
  /** Model (inference) cost; null when no provider carries a price. */
  cost_usd: number | null
  /** What the channel's DigitalOcean sandboxes cost; null when none ran or none was priced. Absent from an older node. */
  infra_cost_usd?: number | null
  /** Sandbox wall-clock hours in the window. Absent from an older node. */
  sandbox_hours?: number
  human_seconds: number
  agent_seconds: number
  sessions: number
  /** Null when no subscription provider reported its limits in the window; absent from an older node. */
  codex_limits?: CodexLimits | null
  setup_failures: number
  verified_sessions: number
  seconds_to_first_verified_candidate: number | null
  interventions: number
  question_wait_seconds: number
  human_wait_seconds: number
}

/**
 * One row of `GET /api/usage`: what the gateway counted for a channel and
 * provider, keyed further by model, local day or session.
 */
export interface UsageTotal {
  channel: string
  provider: string
  model: string | null
  requests: number
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  cache_write_tokens: number
  /** Distinct sessions behind the row. */
  sessions: number
  /** Null when the provider carries no price. */
  cost_usd: number | null
  /** `YYYY-MM-DD`, when grouped by day. */
  day?: string
  /** When grouped by session. */
  session_id?: string
  title?: string
  work_item_id?: string
  /** The newest decided review of the session's change. */
  review?: 'accepted' | 'rejected'
}

/** One repository this node has run sessions against. */
export interface RecentRepo {
  repo_path: string
  last_used_ms: number
  sessions: number
}

/** A clone the node manages under its own state, ready before any session. */
export interface ManagedRepo {
  repo_path: string
  full_name: string
  host: string
}

/** One repository as a forge lists it. */
export interface ForgeRepo {
  host: string
  owner: string
  name: string
  full_name: string
  private: boolean
  default_branch: string | null
  pushed_at: string | null
}

/** One bounded forge page. `complete` is false while another page remains or
 * the provider returned malformed pagination metadata. */
export interface ForgeList {
  forge: string
  repos: ForgeRepo[]
  next_cursor?: string
  complete: boolean
  error?: string
}

export interface PolicyRule {
  id: string
  verdict: 'allow' | 'ask' | 'deny'
  reason: string
  kinds: string[]
  channels: string[]
  matches: string[]
  /** Globs per argument, or `slug_working_note = true`. */
  args: Record<string, string[] | boolean>
}

/** A narrow local authority decision. It never edits the signed policy bundle. */
export interface AuthorityGrant {
  id: string
  action:
    | 'merge'
    | 'publish'
    | 'deploy'
    /** One call to a plugin tool its manifest marks consequential. */
    | 'plugin_call'
    /** The node's own Jira transition, before Jira became a plugin's: past grants only. */
    | 'ticket_transition'
    /** An interactive terminal in one session's workspace. Bound to that session. */
    | 'terminal'
    /** A pattern on the channel's fetch allow list (`web_fetch`): its target is a URL or host glob. */
    | 'fetch'
  verdict: 'allow' | 'ask' | 'deny'
  target: string
  channel: string
  session_id: string | null
  revision: string | null
  expires_ms: number | null
  revoked_ms: number | null
  reason: string
  created_ms: number
}

export interface Queue {
  waiting: Permission[]
  reviews: Review[]
  /** Nightly memory-promotion batches, decided per item. */
  promotions: Promotion[]
  running: Session[]
  ended: Session[]
  /** Allowed calls that ended failed or uncertain in the last day, newest
      first. Absent from an older node. */
  failed?: FailedAllowed[]
}

/** An allowed call that did not run, or may not have, as the queue lists it. */
export interface FailedAllowed {
  id: string
  tool: string
  title: string
  channel: string
  session_id: string | null
  state: 'failed' | 'uncertain'
  reason: string | null
  stale: boolean
  finished_ms: number | null
}

/** A document as the node keeps it. `body` is empty in listings. */
export interface Document {
  id: string
  channel: string
  slug: string
  kind: string
  title: string
  body: string
  hash: string
  format: 'markdown' | 'html'
  entry_path?: string | null
  source_name?: string | null
  bundle_files?: { path: string; media_type: string; size_bytes: number }[]
  site: string
  hlc_ms: number
  deleted: number
  /** 1 when archived: kept and readable, but out of listings and search. */
  archived?: number
  /** 1 when pinned: included in full in every session's orientation. */
  pinned?: number
  created_ms: number
  updated_ms: number
}

/** A kind a document is filed under, as the node lists them
 *  (`GET /api/docs/kinds`): the operator's `[[docs.kind]]` entries, then the
 *  reserved kinds, then `other`. */
export interface DocKindInfo {
  kind: string
  label: string
  description: string
  /** Written unattended by the shipped policy (`slug_working_note`). */
  working_note: boolean
  /** Built into the node; no configuration changes it. */
  reserved: boolean
}

/** A memory as the node keeps it. */
export interface Memory {
  id: string
  channel: string
  scope: string
  scope_ref: string | null
  kind: 'directive' | 'fact' | 'lesson' | 'episode' | string
  body: string
  source_session: string | null
  source_node: string | null
  confidence: number
  state: 'candidate' | 'proposed' | 'active' | 'promoted' | 'rejected' | 'retired' | string
  /** The memory this one would replace: a correction an agent retained. */
  supersedes?: string | null
  site: string
  hlc_ms: number
  deleted: number
  created_ms: number
  updated_ms: number
}

/** A search hit across memories and documents. */
export interface RecallHit {
  kind: string
  id: string
  format?: 'markdown' | 'html' | null
  slug: string | null
  title: string | null
  text: string
  scope: string | null
  confidence: number | null
  rank: number
  /** Memories only: a correction waiting for the operator would replace this. */
  correction_pending?: string
}

/** A promotion batch as the node keeps it; `items_json` holds the memories. */
export interface Promotion {
  id: string
  channel: string
  items_json: string
  state: 'open' | 'decided'
  verdicts_json: string | null
  decided_by: string | null
  decided_ms: number | null
  site: string
  hlc_ms: number
  created_ms: number
}

export interface PromotionItem {
  memory_id: string
  kind: 'fact' | 'lesson' | 'episode'
  scope: string
  scope_ref: string | null
  body: string
  confidence: number
  source_session: string | null
  source_node: string | null
  created_ms: number
  /** The memory this correction would replace; promoting it retires that one. */
  supersedes?: string | null
  /** That memory as it reads now, added by GET /api/promotions/{id}. */
  replaces?: { id: string; kind: string; scope: string; scope_ref: string | null; body: string; state: string } | null
}

/** A verdict on one item: the bare legacy form, or an object carrying an
 * edited body alongside a promoted item's verdict. */
export type PromotionVerdict = 'promote' | 'reject' | { verdict: 'promote' | 'reject'; body?: string }

export function promotionItems(p: Promotion): PromotionItem[] {
  try {
    return JSON.parse(p.items_json) as PromotionItem[]
  } catch {
    return []
  }
}

export type Frame =
  | ({ type: 'event' } & Event)
  | { type: 'chunk'; session_id: string; message_id: string | null; kind: string; text: string }
  | { type: 'tool_update'; session_id: string; tool_call_id: string; status: string | null; output?: string | null }
  | ({ type: 'session' } & Session)
  | { type: 'queue'; waiting: Permission[] }
  | { type: 'reviews'; waiting: Review[] }
  | ({ type: 'node' } & NodeInfo)
  | ({ type: 'mesh' } & MeshState)
  | { type: 'providers'; providers: ProviderInfo[] }
  | { type: 'promotions'; waiting: Promotion[] }
  | { type: 'changes'; channel: string; changes: { table: string; id: string; op: string }[] }
  | { type: 'name'; channel: string; kind: string; id: string; name: string | null }
  | ({ type: 'awake' } & AwakeState)
  | ({ type: 'restart' } & RestartStatus)
  | ({ type: 'publication' } & PublicationProgress)
  | { type: 'review_detail'; review_id: string }
  | { type: 'schedules' }

export const TERMINAL_STATES: SessionState[] = ['closed', 'killed_budget', 'failed']

export function isTerminal(state: SessionState): boolean {
  return TERMINAL_STATES.includes(state)
}

export function permissionOptions(p: Permission): { option_id: string; name: string; kind: string }[] {
  // The node stores the options as the harness sent them, which for ACP is
  // camelCase; the interface normalises rather than assuming.
  try {
    const raw = JSON.parse(p.options) as Record<string, string>[]
    return raw.map((o) => ({
      option_id: o.option_id ?? o.optionId ?? '',
      name: o.name ?? '',
      kind: o.kind ?? '',
    }))
  } catch {
    return []
  }
}

/** One boundary check, as the node reports it. */
export interface BoundaryCheck {
  id: string
  ok: boolean
  /** Not passed yet, and not failed: the node is fetching what it needs. */
  pending?: boolean
  detail: string
}

/** One capability a provider's checks established, or did not (`value` null). */
export interface CapabilityLine {
  capability: string
  value: string | null
  check: string | null
  detail: string
}

/** Whether one catalogue service runs in a provider's sandboxes, and why not. */
export interface ServiceSupport {
  name: string
  ok: boolean
  why?: string
}

/** A provider elsewhere (DigitalOcean) as the node sees it now. */
export interface Elsewhere {
  /** `address`, `hub relay` or `hub url`: how its sandboxes reach the node. */
  reach: string
  /** What they dial. */
  dial: string
  /** The one destination each sandbox's egress admits. */
  egress: string[]
  /** `off`, `overflow` or `prefer`. */
  placement: string
  healthy: boolean
  why?: string
  capacity: { running: number; limit: number | null }
  services: ServiceSupport[]
  /** The uid a sandbox's supervisor must say it runs as. */
  expected_uid: number | null
  /** What the last sandbox to connect said of itself; absent until one has. */
  reported: { version: string; uid: number | null } | null
  /**
   * The size a new sandbox with no memory floor is made at (`[digitalocean] size`, or the
   * cheapest with at least 2 GiB), its memory and hourly price. Absent when none can be chosen;
   * a configured size with the catalog not read has no memory or price.
   */
  size?: string
  memory_mb?: number
  price_per_hour_usd?: number
  /** Why no size can be chosen, so a sandbox there would be refused. */
  size_error?: string
  /** `[digitalocean] size`, when set. */
  configured_size?: string
  /** Why the runtime's size catalog could not be read. */
  catalog_error?: string
  /** Each `[placement]` `require.memory` floor and the size it resolves to. Absent from an older node. */
  floors?: SizeFloor[]
  /** Today's sandbox spend against the limit. Absent from an older node. */
  spend?: InfraSpend
}

/** One `[placement]` entry's memory floor and the size a sandbox under it is made at. */
export interface SizeFloor {
  /** `channel <name>`, or a repository's path. */
  scope: string
  /** As written: `4Gi`. */
  memory: string
  size?: string
  memory_mb?: number
  price_per_hour_usd?: number
  /** Why no size meets it. */
  error?: string
}

/** Today's infrastructure spend (sandboxes and searches) against `[spend] infra_usd_per_day`. */
export interface InfraSpend {
  /** Sandboxes and searches together. */
  today_usd: number
  /** Of `today_usd`, what today's `web_search` calls cost, and how many were sent. Absent from older nodes. */
  search_usd?: number
  searches?: number
  limit_usd: number | null
  /** `under`, `near`, `at`, or `none` when no limit is set. */
  state: 'under' | 'near' | 'at' | 'none'
  running: number
  unpriced: number
}

/** One sandbox's lifetime on an elastic provider. */
export interface SandboxUsage {
  sandbox_id: string
  provider: string
  name: string | null
  kind: string
  session_id: string | null
  channel: string | null
  size: string | null
  price_per_hour_usd: number | null
  started_ms: number
  ended_ms: number | null
  end_reason: string | null
}

/** What a session's sandboxes cost, beside its model cost. */
/** How current the node's copy of a sandboxed session's work is
 * (`files_sync` on `GET /api/sessions/:id`): from its running sandbox, or,
 * once that has ended, from its last `workspace_sync` event. */
export interface FilesSync {
  /** When the node's copy last matched the sandbox's. */
  last_ok_ms: number | null
  /** Failed take-backs in a row. */
  failures: number
  last_error: string | null
  /** A take-back is running now. */
  in_flight: boolean
  /** The sandbox is running. */
  live: boolean
  /** From the last event, once the sandbox has ended. */
  outcome?: 'ok' | 'failed' | 'timed_out'
  why?: string
}

export interface SessionRuntime {
  cost_usd: number | null
  hours: number
  running: boolean
  sandboxes: SandboxUsage[]
}

/** One row of `GET /api/usage/infra`. */
export interface InfraTotal {
  provider: string
  channel: string | null
  day: string | null
  session_id: string | null
  size: string | null
  kind: string | null
  sandboxes: number
  hours: number
  /** Null when no sandbox in the row was priced. */
  cost_usd: number | null
  unpriced: number
}

/**
 * What a sandbox provider can promise: the node's own runtime as its
 * boundary checks show it (reported), or a provider elsewhere as placement
 * holds sessions to it (`enforced`).
 */
export interface ProviderCapabilities {
  provider: string
  verified: boolean
  lines: CapabilityLine[]
  enforced: boolean
  /** Absent for the node's own runtime, and from a node that predates it. */
  elsewhere?: Elsewhere
  /**
   * A local runtime's room for one more session (and its checks on Kubernetes)
   * (`free_cpu`, `free_memory`, `needs_cpu`, `needs_memory` in millicores
   * and bytes, `fits`, and `awaits_node` when a sandbox pool has no node
   * yet and the autoscaler adds one), or `unread` with why it was not read.
   * A cluster's only. Absent elsewhere and from older nodes.
   */
  room?: Record<string, unknown>
  /** Apple and Podman: sessions and checks running against their limits. */
  load?: import('./capabilities').Load
}

export interface BoundaryResult {
  state: string
  checks: { checks: BoundaryCheck[] }
  /** Absent from a node that predates provider capabilities. */
  providers?: ProviderCapabilities[]
}

/** The settings the interface writes, and the context it needs to explain them. */
/** One model a node declares under a provider: what the picker offers and a declaring harness is told. */
export interface ModelDecl {
  id: string
  name?: string
  context?: number
  /** Several tool calls in one response (the native harness); absent, on. */
  parallel_tools?: boolean
  /** A reasoning model's effort, on the Responses wire (the native harness); absent, the provider's default. */
  reasoning_effort?: string
  /** Leave it out of the picker and the harness's catalogue, discovered or declared. */
  hidden?: boolean
}

/** One model as its provider listed it (`GET /api/node/catalogue`). */
export interface DiscoveredModel {
  id: string
  name?: string
  context?: number | null
  efforts?: string[]
  default_effort?: string | null
  parallel_tools?: boolean | null
  deprecated_at?: string | null
  retires_at?: string | null
}

/** A provider's list as the node last fetched it, and the merged list the picker offers. */
/** One provider's list as one of its sign-ins last fetched it. */
export interface CatalogueList {
  models: DiscoveredModel[]
  fetched_ms: number | null
  error?: string | null
  error_ms?: number | null
}

/** One model as the picker is offered it: the provider's list with the declared overrides over it. */
export interface MergedModel {
  id: string
  name: string
  context: number
  parallel_tools: boolean
  reasoning_effort: string | null
  efforts: string[]
  default_effort: string | null
  retires_at: string | null
}

export interface ProviderCatalogue {
  discover: boolean
  /** The primary sign-in's list, for one-sign-in providers and older readers. */
  catalogue: CatalogueList | null
  merged: MergedModel[]
  /** The sign-in `catalogue` and `merged` describe. */
  primary_sign_in?: string | null
  /** Each usable sign-in's own list, by credential name. */
  sign_ins?: Record<string, { channels: string[]; catalogue: CatalogueList | null; merged: MergedModel[] }>
}

/** A provider entry as the settings pane sees it: the catalogue is writable, the rest is context. */
export interface ProviderConfig {
  shape: string
  upstream: string
  credential: string
  login: string | null
  models: ModelDecl[]
}

export interface NodeConfig {
  node_name: string
  harness: { id: string; version: string; tools: string[] }
  session: { budget_tokens: number; permission_timeout_secs: number; default_channel: string }
  review: { max_diff_lines: number; max_files: number }
  gateway: { allow_hosts: string[] }
  publish: { gh: string; glab: string; git: string }
  boundary: { podman: string }
  external: { enabled: boolean }
  providers: Record<string, ProviderConfig>
  readonly: { hub_url: string | null; runtime: string; config_path: string }
  running: { harness_id: string; harness_version: string; node_name: string }
  /** The file's version: what a `PATCH /api/config` is decided against. */
  hash: string
  /** The version the running node's live keys came from. */
  running_hash?: string
  /** Migrations the node made to node.toml at start, each with where the original is kept. */
  migrations?: { name: string; summary: string; backup: string }[]
  /** node.toml as written, secrets (and keys the node does not read) as `redacted`. */
  document: Record<string, unknown>
  /** node.toml as it loads, every default filled in, redacted the same way. */
  effective: Record<string, unknown>
  /** The redacted document as TOML text, without the file's comments. */
  toml: string
  /** The placeholder shown in place of a secret's value. */
  redacted: string
  /** What each key is (`config_schema.rs`). */
  keys: ConfigKeySpec[]
}

/** One `node.toml` key as the node describes it. A map's entries are `*`;
    an array of tables' fields sit under the array's own name. */
export interface ConfigKeySpec {
  key: string
  /** `live`: the next session or check uses it. `restart`: after a restart. */
  apply: 'live' | 'restart'
  admin: boolean
  /** Names a program the node runs (or what that program runs). */
  exec_path: boolean
  /** Names a file or directory on the host. */
  fs_path: boolean
  path: string | null
  /** Written, never read back. */
  secret: boolean
  /** False for a key only the host's own node.toml may change. */
  editable: boolean
  /** Whether an edit made at the node itself may change it (all but the
      state mount). */
  editable_at_node?: boolean
  why_not?: string
  /** False for a key no peer changes, even one the node lets administer it
      (`[auth]`, `[mesh]`, where credentials go, and host-only keys), with why. */
  editable_by_peer?: boolean
  /** What the key holds, traced from the structs that read it. */
  shape?: ConfigShape
  /** The array of tables the key is a field of (`service`, `repo`,
      `providers.*.models`), whose entries are edited whole. */
  array?: string
}

/** A node's `node.toml` read through `GET /api/nodes/{id}/config`: what that
    node's own `GET /api/config` shows, and which node it is. */
export interface PeerNodeConfig extends NodeConfig {
  node: { id: string; name: string; is_self: boolean }
}

/** What a key holds (`config_schema::Shape`). */
export interface ConfigShape {
  kind: 'bool' | 'integer' | 'float' | 'string' | 'list' | 'enum' | 'map' | 'table' | 'any'
  item?: string
  choices?: string[]
  /** Left out, it means none (or "work it out"), not a default value. */
  optional: boolean
}

/** One typed edit of node.toml (`PATCH /api/config`). Keys are dotted
    paths as the file writes them: `publish.gh`, `repo[2].egress`. */
export type ConfigOp =
  | { op: 'set'; key: string; value: unknown }
  | { op: 'remove'; key: string }
  | { op: 'insert'; array: string; index?: number; entry: Record<string, unknown> }
  | { op: 'reorder'; array: string; order: number[] }

export interface ConfigPatchResult {
  changed: string[]
  hash: string
  old_hash?: string
  restart_required: boolean
  audit_id?: string | null
}

/** One `[[repo]]` entry, as `node.toml` holds it. */
export interface RepoEntry {
  path: string
  image?: string
  dockerfile?: string
  context?: string
  /** Root steps on the stock base, in place of `image` and `dockerfile`. */
  build?: string[]
  /** The repository's required checks. Absent or empty: none run. */
  checks?: string[]
  timeout_secs?: number
  prepare: string[]
  egress: string[]
  session_egress?: boolean
  /** Catalogue services whose data this repository keeps between sessions. */
  service_volumes?: string[]
  /** How this repository's commits reach the forge. Not edited here. */
  commits?: 'squash' | 'keep'
  /** Its commit-subject and branch rules. Not edited here. */
  style?: Record<string, unknown>
  /** Whether a push straight to its base is warned of. Not edited here. */
  warn_direct?: boolean
}

/** One build of a repository's image on this node. */
export interface RepoImageBuild {
  id: string
  repo_path: string
  /** `base`: what checks run in. `session:<harness>`: that, with the harness layered on. */
  kind: string
  source_ref: string
  source_commit: string
  image: string
  status: 'building' | 'ready' | 'failed'
  log_tail: string
  error: string
  /** Commands the entry names that the image has no tool for. */
  warnings: string[]
  started_ms: number
  finished_ms: number | null
}

/** How one node's builds of a channel's repository stand against its current record. */
export interface RepoNodeBuild {
  node: string
  name: string
  /** `pending`: the node has not yet built the current record. */
  state: 'built' | 'rebuilding' | 'failed' | 'no_builder' | 'pending'
  /** What it is doing, or failed at: `image`, `snapshot` or `cleanup`. */
  step?: string | null
  error?: string | null
  /** The hub has not heard from the node lately. */
  away: boolean
  at_ms: number
}

/** A channel setting (a manifest item or a channel-wide grant) its nodes
    held differently before the operator key signed it, waiting for the
    operator to pick the one the channel keeps (`GET /api/channels/waiting`). */
/** Where one plugin's data lives on a channel (`GET /api/channels/{name}/plugins`, #1303). */
export interface ChannelPlugin {
  name: string
  /** Its `[ui]` title, when it has one and runs on this node. */
  title: string | null
  /** Whether this node runs it. */
  installed: boolean
  /** Whether its manifest opts in to one owner node per channel (`replica = "snapshot"`). */
  replica: boolean
  /** The node the channel's record names as its owner. */
  owner: string | null
  owner_since_ms: number | null
  /** The read copy this node holds, when another node owns the data and has sent one. */
  copy?: { sha256: string; version: string; schema: number; taken_ms: number; received_ms: number; from: string } | null
  /** A newer copy whose data schema this node's build cannot read yet, kept until an update reads it. */
  newer?: { sha256: string; version: string; schema: number; taken_ms: number; received_ms: number; from: string } | null
  /** What this node, as the owner, last sent the channel's other nodes. */
  sent?: { sha256: string; taken_ms: number; pieces: number } | null
  /** A move of its data this node asked for, waiting for the owner's last snapshot. */
  moving?: { from: string; to: string; started_ms: number } | null
}

export interface ChannelPlugins {
  channel: string
  plugins: ChannelPlugin[]
  /** The nodes holding the channel, any of which may own a plugin's data. */
  holders: string[]
  /** This node's id. */
  self?: string
  /** Whether this node can name an owner: it holds the operator key in a mesh that pins it. */
  can_set: boolean
}

export interface WaitingChannelSetting {
  channel: string
  /** `manifest/<kind>/<name>` or `grant/<id>`. */
  key: string
  kind: 'manifest' | 'grant'
  why: string
  record: { issued_ms: number; value: unknown; removed: boolean } | null
  proposals: { node: string; value: unknown; received_ms: number }[]
}

/** What `PUT /api/repos/environments` answers. */
export interface RepoEnvironmentsSaved {
  changed: boolean
  /** Repositories whose change waits for a node holding the operator key. */
  forwarded?: string[]
  restart_required: boolean
  /** node.toml's version after the save. */
  hash: string
}

export interface RepoEnvironments {
  can_build: boolean
  /** node.toml's version: a save names the one its table was read from. */
  hash: string
  /** Preset name, and the hosts it opens. */
  presets: [string, string[]][]
  /**
   * `refused`: why this node runs nothing for the entry (an image off its stock base).
   * `unbuilt`: repositories whose last attempt built nothing a build shows, and why.
   * `ensuring`: repositories the node is building for, or waiting to.
   */
  entries: {
    entry: RepoEntry
    builds: RepoImageBuild[]
    refused?: string | null
    unbuilt?: RepoUnbuilt[]
    ensuring?: string[]
    /** The channel whose signed record this entry is: the same on every node that holds it. */
    channel?: { name: string; issued_ms: number; nodes?: RepoNodeBuild[] } | null
  }[]
  /** Whether this node holds the operator key, which signs a change to a channel's entry. */
  holds_operator_key?: boolean
  /** `[[repo]]` entries, this node's or another's, waiting for the operator before a channel owns them. */
  waiting?: RepoWaiting[]
  forwarded?: RepoForwarded[]
}

export interface RepoWaiting {
  repo: string
  why: string
  record?: { channel: string; issued_ms: number; entry?: RepoEntry | null; removed: boolean } | null
  /** Each node's `[[repo]]` entry, and each change a node without the
      operator key made (`edit`, removing the setup when `removed`). */
  proposals: {
    node: string
    channel?: string | null
    entry?: RepoEntry | null
    received_ms: number
    edit?: boolean
    removed?: boolean
    made_ms?: number
  }[]
}

/** A change this node made to a channel's setup, waiting for the operator key's operator. */
export interface RepoForwarded {
  repo: string
  channel?: string | null
  entry?: RepoEntry | null
  removed: boolean
  made_ms: number
}

/**
 * Why a repository's last attempt built nothing a build row shows: the
 * builder was unavailable, say. Cleared once an image builds.
 */
export interface RepoUnbuilt {
  repo_path: string
  reason: string
  /** The earlier image runs keep using, if one stands. */
  using: string | null
  at_ms: number
}

/** One thing an operator put in a channel's launch manifest. */
export interface ManifestItem {
  channel: string
  kind: 'skill' | 'instruction' | 'agent'
  name: string
  source: string
  digest: string
  body: string
  warnings: string[]
  imported_ms: number
}

/** A built manifest: what a launch on this channel would stage. */
export interface LaunchManifest {
  channel: string
  revision: number
  digest: string
  skills: { name: string; description: string; source: string; digest: string }[]
  instructions: { name: string; body: string }[]
  agents: { name: string; body: string }[]
  providers: string[]
  policy_revision: string
}

export interface ManifestView {
  channel: string
  items: ManifestItem[]
  /** The latest revision this node recorded, which running sessions may hold. */
  recorded: LaunchManifest | null
  /** What the next launch would build. Null when it would be refused. */
  next: LaunchManifest | null
  /** Why it would be refused, when it would. */
  error: string | null
}

export interface EnrollStatus {
  lines: string[]
  done: boolean
  error: string | null
  channels: string[]
  restart_required: boolean
}

/** One runtime volume or state directory, and what a storage sweep makes of it. */
/** A repository's persistent volume for one catalogue service
 *  (`GET /api/maintenance/service-volumes`). */
export interface ServiceVolume {
  volume: string
  repo: string
  service: string
  created_ms: number
  /** When a session last mounted it. */
  used_ms: number
  bytes: number
  /** A running session holds it: a reset waits for that session to end. */
  live: boolean
  /** The repository's entry still names the service. */
  mounted: boolean
}

/** One kind of data a node holds (`GET /api/maintenance/data`). */
export interface Holding {
  kind: string
  label: string
  unit: string
  count: number
  bytes: number
  delete: { path: string; label: string } | null
  propagation: string
}

/** One tool another MCP server lists, as `GET /api/mcp-servers` reports it. */
export interface McpServerTool {
  name: string
  remote: string
  description: string
  /** What the server's entry says of it, by its allow, ask and deny lists. */
  setting: 'allow' | 'ask' | 'deny' | null
  /** How a call to it is answered now, policy included. */
  decision: 'allow' | 'ask' | 'deny'
  rule_id: string | null
}

/** One plugin process, on one channel, as the node's supervisor sees it. */
export interface PluginInstance {
  plugin: string
  channel: string
  state: 'starting' | 'ready' | 'backing_off' | 'unhealthy' | 'stopped'
  pid: number | null
  started_ms: number | null
  uptime_secs: number | null
  /** Starts again after a failure. */
  restarts: number
  /** While it backs off, how long the wait is. */
  backoff_ms: number | null
  last_error: string | null
  version: string | null
  digest: string | null
}

/** One tool an active plugin build declares, as `GET /api/plugins` reports it. */
export interface PluginTool {
  /** As agents call it, `<plugin>__<tool>`. */
  name: string
  tool: string
  /** What the plugin says the tool does. It decides nothing. */
  hint: 'read' | 'write'
  consequential: boolean
  /** What the operator's `[[plugin]]` entry says of it, by its allow, ask and deny lists. */
  setting: 'allow' | 'ask' | 'deny' | null
  /** How a call to it is answered now, policy included, on a channel no rule is scoped to. */
  decision: 'allow' | 'ask' | 'deny'
  rule_id: string | null
}

/** An installed plugin (`GET /api/plugins`), only what Settings shows. */
export interface PluginSummary {
  name: string
  repo: string
  state: string
  active: {
    version: string
    tools: string[]
    /** Whether its manifest has `[ui]`, and the title its navigation entry takes. */
    ui?: boolean
    ui_title?: string | null
    /** The archive's digest: the icon's cache key. */
    digest?: string
    /** Whether the page has an icon the node serves at `/api/plugins/{name}/icon`. */
    icon?: boolean
  } | null
  /** The build before the active one, which a rollback makes active again. */
  previous?: PluginBuild | null
  /** A build staged and put to the operator on an install or update card. */
  pending?: (PluginBuild & { approval_id: string; approval_state: string | null }) | null
  instances: PluginInstance[]
  /** The active build's tools; empty while none is active, and from an older node. */
  tools?: PluginTool[]
  /** Its `[[plugin]]` entry's `channels`: `null` when unset, so every channel its credentials allow. */
  channels?: string[] | null
  /** The node's channels it is offered on now, by both rules; `null` with no active build,
      absent from an older node. */
  offered_on?: string[] | null
}

/** One build of a plugin, as `GET /api/plugins` names it. */
export interface PluginBuild {
  version: string
  digest: string
}

/** What `POST /api/plugins/{name}/update` answers: the active build is the
    latest already, or the update card it raised (or found waiting, `new`
    false). */
export type PluginOffered =
  | { up_to_date: true; version: string; digest: string }
  | {
      up_to_date?: undefined
      name: string
      version: string
      from_version: string | null
      digest: string
      approval_id: string
      channel: string
      new: boolean
    }

/** A plugin's UI opened for one channel (`POST /api/plugins/{name}/ui`): the
    frame's address on the plugin's own loopback origin, with its capability token. */
export interface PluginUiOpen {
  /** A path on the node's origin (`/plugin-ui/t/<token>/...`). */
  url: string
  title: string
  channel: string
  expires_ms: number
  /** The capability token in `url`, to ask how the page stands. */
  token?: string
  /** Where the page's API is answered when this node holds only a read
      copy of the plugin's data: the owner, relayed; or the read copy, the
      owner being away. Absent on the owner, or for a plugin with no owner. */
  source?: PluginPageSource | null
}

export type PluginPageSource =
  | { mode: 'relayed'; owner: string; owner_name: string }
  | { mode: 'read_copy'; owner: string; owner_name: string; taken_ms: number }

/** One `[[mcp_server]]` as the node sees it now. */
export interface McpServerStatus {
  name: string
  url: string
  /** A server the node starts itself, over stdio. */
  command?: string
  /** Channels its process runs for now. */
  running?: string[]
  /** Its last start failure or exit, with the tail of its stderr. */
  last_exit?: string | null
  channels: string[]
  credential: string | null
  listed: boolean
  listed_secs_ago: number | null
  error: string | null
  tools: McpServerTool[]
}

export interface DataInventory {
  database_bytes: number
  total_bytes: number
  holdings: Holding[]
}

export interface StorageItem {
  /** `builder` is the image builder's cache: always listed, reclaimed only when asked. */
  kind: 'volume' | 'directory' | 'container' | 'file' | 'image' | 'builder'
  name: string
  remove: boolean
  reason: string
  removed?: boolean
  error?: string
  /** Bytes: what an image frees, or what a builder's cache takes on disk. */
  size?: number
  /** Bytes of host disk a reclaimed builder returned. */
  freed?: number
}

/** The runtime-storage sweep on the node's timer (`[gc]`), and its last run. */
export interface StorageSchedule {
  /** The interval in force; null while the sweep is off. */
  every_secs: number | null
  next_ms: number | null
  last: {
    started_ms: number
    finished_ms: number
    archived: number
    /** Sessions left unarchived because their review or publication is open. */
    held: string[]
    removed: number
    bytes: number
    failures: { kind: string; name: string; error: string }[]
    error?: string
  } | null
}

export interface StorageScheduled {
  scheduled: StorageSchedule
  /** The schedule as one line, as `tracon gc` prints it. */
  scheduled_line: string
}

/** A label an external harness called under on a channel, and what is known of it. */
export interface ExternalLane {
  channel: string
  lane: string | null
  last_ms: number
  calls: number
  /** Approvals it asked for and reviews it submitted that are still open. */
  pending: number
  /** Its harness processes still alive; null when none named its process. */
  running: number | null
}

export interface ExternalView {
  enabled: boolean
  channels: string[]
  lanes: ExternalLane[]
  stopped: string[]
}

/** An agent through a `[remote]` gateway, by the lane its verified token makes. */
export interface RemoteLane {
  channel: string
  /** `remote:<gateway>/<subject>`. */
  lane: string
  gateway: string
  subject: string
  last_ms: number
  calls: number
  /** Approvals it asked for that are still open. */
  pending: number
}

export interface RemoteGateway {
  name: string
  issuer: string
  audience: string
  channels: string[]
  subjects: string[]
  max_ttl_secs: number
  doors: { channel: string; url: string }[]
}

export interface RemoteView {
  enabled: boolean
  listen: string
  gateways: RemoteGateway[]
  lanes: RemoteLane[]
  /** Channels where remote agents are stopped. */
  stopped: string[]
}

export interface ExternalEvent {
  seq: number
  channel: string
  node_id: string
  lane: string | null
  kind: string
  ref_id: string | null
  payload: Record<string, unknown>
  at_ms: number
  /** Who it came from: `external`, `operator`, `plugin` or `remote`. */
  caller?: 'external' | 'operator' | 'plugin' | 'remote'
}

export interface OwnerDetail {
  state: 'fetched' | 'moved' | 'unreachable'
  reason?: string
}

/** Something a repository asks of preparation that the node does not do, and
    where the same work belongs. */
export interface PreparationIncompatibility {
  source: string
  item: string
  reason: string
  instead: string | null
  blocking: boolean
}

/** What preparing a checkout would do, read before launch. */
export interface PreparationPreview {
  repo: string
  image: string
  image_source: string
  devcontainer_image: string | null
  lockfiles: string[]
  install: string | null
  prepare: string[]
  egress: string[]
  incompatible: PreparationIncompatibility[]
  ready: boolean
}

/** What one path (investigate, verify, publish) needs that the repository or
    channel lacks. `missing` stops a session on that path; `notes` do not. */
export interface ReadinessGap {
  key: string
  message: string
}

export interface PathReadiness {
  purpose: 'investigate' | 'verify' | 'publish'
  ready: boolean
  missing: ReadinessGap[]
  notes: ReadinessGap[]
}

export interface RepoReadiness {
  channel: string
  repo: string
  investigate: PathReadiness
  verify: PathReadiness
  publish: PathReadiness
}

/** One attempt at a piece of work: a session that held the item, or one in a plain session's lineage. */
export interface ContinuationAttempt {
  id: string
  phase: string
  model: string
  harness: string
  state: string
  end_reason: string | null
  last_error: string | null
  tokens_used: number
  created_ms: number
  continued_from: string | null
  parent_session: string | null
  archived: boolean
}

export type NextActionKind =
  | 'done'
  | 'start'
  | 'watch'
  | 'answer'
  | 'resume'
  | 'unblock'
  | 'execute'
  | 'continue'
  | 'change_approach'
  | 'merge'
  | 'accept'
  | 'close'

/** The request the work's change was published as, as the node last saw it. */
export interface ContinuationFollow {
  url: string
  /** `PR #149`, or `MR !12` on GitLab. */
  label: string
  state: 'open' | 'merged' | 'closed'
  failed: string[]
  new_comments: number
  changes_requested: boolean
}

/** The work-level continuation view, as the node derives it from recorded state. */
export interface Continuation {
  kind: 'item' | 'session'
  id: string
  channel: string
  intent: { title: string; body: string; source: 'item' | 'prompt' | 'none' }
  attempts: ContinuationAttempt[]
  blockers: string[]
  next: { kind: NextActionKind; text: string; session_id: string | null }
  workspace: { id: string; branch: string; session_id: string } | null
  decisions: {
    plan: string | null
    answered: { session_id: string; kind: 'permission' | 'question'; asked: string; answer: string; at_ms: number }[]
  }
  evidence: {
    reviews: {
      id: string
      session_id: string | null
      title: string
      state: string
      verdict_reason: string | null
      publish_result: string | null
      /** The published request as the forge last showed it: open, merged or closed. Absent from older nodes. */
      forge_state?: string | null
      head_sha: string
      created_ms: number
    }[]
    shown: { id: string; session_id: string | null; title: string; head_sha: string; stale: boolean; created_ms: number; proposal?: boolean }[]
  }
  follow: ContinuationFollow | null
  /** `close`: the task is open and the operator may close it. `accept`: the
   *  candidate an acceptance would judge, for a task set to need one; absent
   *  from older nodes. */
  actions: { continue_from: string | null; abandon: boolean; close: boolean; accept?: string | null }
}

/** When a schedule fires: once, or every unit at a time of day in a zone. */
export type ScheduleRule =
  | { kind: 'once'; at_ms: number }
  | {
      kind: 'every'
      unit: 'hour' | 'day' | 'weekday' | 'week'
      /** `HH:MM`; for an hour, the minute past it (`MM`). */
      at: string
      tz: string
      /** A week's day. */
      on?: 'mon' | 'tue' | 'wed' | 'thu' | 'fri' | 'sat' | 'sun'
    }

/** What each run of a schedule starts. */
export interface ScheduleStart {
  prompt: string
  repo_path: string
  branch?: string
  base?: string
  model?: string
  harness?: string
  phase?: 'plan' | 'execute'
  budget_tokens?: number
  execute_on?: string
}

/** One firing of a schedule. */
export interface ScheduleRun {
  id: string
  schedule_id: string
  due_ms: number
  fired_ms: number
  manual: boolean
  session_id: string | null
  work_item_id: string | null
  outcome: 'starting' | 'started' | 'skipped' | 'failed' | 'succeeded'
  detail: string | null
  ended_ms: number | null
}

/** A schedule, kept on the node that runs it (`/api/schedules`). */
export interface Schedule {
  id: string
  node_id: string
  /** The node's name, as the listing names it. */
  node_name?: string
  channel: string
  name: string
  start: ScheduleStart
  rule: ScheduleRule
  /** The rule in words: "every weekday at 09:00 (UTC)". */
  describe: string | null
  overlap: 'skip' | 'start'
  pause_after: number | null
  /** Its runs keep their sandbox while they wait on you, rather than giving it back. */
  keep_sandbox?: boolean
  paused: { at_ms: number; reason: string | null } | null
  next_due_ms: number | null
  failures_in_a_row: number
  created_ms: number
  updated_ms: number
  /** Its last runs, latest first. */
  runs: ScheduleRun[]
  /** Kept on this node. False: a peer's, as it last reported it. */
  here?: boolean
  /** A peer's: when it last reported its schedules. */
  reported_ms?: number
  /** A peer's that cannot be reached now: why it cannot be changed. */
  unreachable?: string | null
}

/** What `POST /api/schedules` takes. */
export interface NewSchedule {
  channel: string
  name?: string
  start: ScheduleStart
  rule: ScheduleRule
  overlap?: 'skip' | 'start'
  pause_after?: number
  keep_sandbox?: boolean
  node_id?: string
}

/** The sessions a coordinator started (`GET /api/sessions/{id}/started`). */
export interface StartedSessions {
  /** What they may spend between them; null leaves it to the channel's `agents.max_tokens`. */
  sessions_budget_tokens: number | null
  sessions: Session[]
}

/** Who started a session an agent started: `session:<id>` or `external`. */
export interface SessionStarter {
  session_id: string
  channel: string
  caller: string
  label: string | null
  started_ms: number
}

/** A repository a session reads beside its own, read-only at `/repos/<name>`. */
export interface AlsoRead {
  repository: string
  /** The branch it is read at; its default branch when null. */
  reference: string | null
  name: string
  /** The commit its copy was made at, once the session started. */
  commit_sha: string | null
}
