// Typed wrappers over the node's API. Errors surface the node's message so the
// interface can say what the node said, not "request failed".

import type { ChannelEmbedding } from './channel-search'
import type { NameKind } from './names'
import type { AttachmentUpload, StagedAttachment } from './attachments'
import type { ReviewThread, createBody } from './reviewThreads'
import type { FoundServers, LocalServer } from './local-server'
import type {
  NewSchedule,
  Schedule,
  ScheduleRun,
  ProviderCatalogue,
  ChangeDraft,
  FollowUp,
  Askable,
  SessionExhaustion,
  SignInWait,
  SetupRebuild,
  ExternalEvent,
  ExternalView,
  RemoteView,
  AuthorityGrant,
  PolicyRule,
  ChannelInfo,
  ChannelMetrics,
  CodexLimits,
  CandidateTransfer,
  CeilingInfo as Ceiling,
  CredentialSummary,
  StorageItem,
  StorageScheduled,
  DataInventory,
  ServiceVolume,
  McpServerStatus,
  PluginBuild,
  PluginInstance,
  PluginOffered,
  PluginSummary,
  PluginUiOpen,
  DocKindInfo,
  Document,
  EnrollStatus,
  Event,
  ForgeList,
  HubRollups,
  ManagedRepo,
  Memory,
  AwakeState,
  RestartMode,
  RestartStatus,
  MeshState,
  ModelOption,
  NodeConfig,
  RepoEnvironments,
  RepoEnvironmentsSaved,
  RepoEntry,
  WaitingChannelSetting,
  ChannelPlugins,
  ConfigOp,
  PeerNodeConfig,
  ConfigPatchResult,
  NodeInfo,
  OperatorIssue,
  OperatorQuestion,
  Promotion,
  PromotionItem,
  PromotionVerdict,
  ProviderConnectResult,
  ProviderInfo,
  PushDevice,
  Queue,
  RecallHit,
  RecentRepo,
  PreparationPreview,
  RepoReadiness,
  SavedContext,
  SavedContextManifest,
  Session,
  SessionUsage,
  ReviewDetails,
  ReviewForge,
  RepoNeeds,
  ReviewHistoryPage,
  ReviewSummary,
  SessionPlan,
  ShownWork,
  ReviewOutputs,
  ReviewDraft,
  ReviewDraftFields,
  TransferImport,
  TransferInboxItem,
  PinOffers,
  RecordsWaiting,
  TransferWaiting,
  TransferStage,
  WorkItem,
  WorkLinks,
  WorkView,
  Project,
  UsageTotal,
  FilesSync,
  ManifestView,
  ReviewerView,
  ForkRequest,
  ForkResult,
  SenderMute,
  SessionStarter,
  StartedSessions,
  AlsoRead,
} from './types'

import type { HtmlBundleSelection } from './html-bundle'
import type { CreationOptionsJSON, RequestOptionsJSON } from './passkey'
import type { DeviceApprovalView, DeviceProof, DeviceStart } from './device'
import type { AnswerProblem, ApprovalDetails } from './approval'
import type { Outgoing, OutgoingAsked } from './outgoing'

/** A document edit that lost to another: the current state comes back. */
export class DocConflict extends Error {
  constructor(
    public hash: string,
    public body: string,
  ) {
    super('the document changed since it was read')
  }
}

/** Another device saved the review draft first; `current` is what it saved. */
export class ReviewDraftConflict extends Error {
  constructor(public current: ReviewDraft | null) {
    super('this draft was changed on another device since you loaded it')
  }
}

/** A name the operator gave a record. */
export interface OperatorName {
  channel: string
  kind: NameKind
  id: string
  name: string
  generated: string
}

/** A record after a rename or a revert: `name` is what it reads as now. */
export interface Renamed {
  kind: NameKind
  id: string
  channel: string
  name: string
  generated: string
}

export interface ResolvedRecord {
  kind: NameKind
  id: string
  name: string
  channel: string
  created_ms: number
}

/** One record, several to choose from, or neither. */
export interface Resolution {
  found?: ResolvedRecord
  candidates?: ResolvedRecord[]
}

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
    /** A compose that wrote the item but could not start the session names it
        here, so the interface can say where the operator's words went. */
    public workItemId?: string,
    /** A 422 that names what to fix, field by field. */
    public fields?: AnswerProblem[],
    /** What kind of refusal this is, where the node says: `step_up_required`
        or `step_up_unavailable` for an admin action. */
    public kind?: string,
    /** Why a step-up cannot happen here (`no_session`, `no_public_origin`,
        `no_passkey`, `enrollment_closed`). */
    public reason?: string,
  ) {
    super(message)
  }
}

/** An admin action the node wants confirmed with a passkey: the challenge
    for exactly the refused request, and the operation it is bound to. */
export interface StepUp {
  op_hash: string
  /** Absent where only home can confirm: this node has no passkey of its
      own, and `home` says where to confirm instead. */
  challenge_id?: string
  options?: RequestOptionsJSON
  expires_ms: number
  /** `METHOD /path`, to say what is being confirmed. */
  action?: string
  /** What is being confirmed, in a line, in the node's own words (from the
      route or the stored approval, never from this client). */
  summary?: string
  /** Where a passkey enrolled at the mesh's home confirms this instead
      (`lib/homeConfirm.ts`). */
  home?: string
}

/** Thrown by a step-up handler whose challenge can no longer be used for a
    device approval (expired, spent, or not on record as a refused request):
    `call` sends the request again, unconfirmed, for a fresh refusal whose
    challenge the node has described, and asks the handler once more. */
export class StaleChallenge extends Error {
  constructor() {
    super('That confirmation is no longer usable; asking again.')
    this.name = 'StaleChallenge'
  }
}

/** How many times `call` re-sends a request for a fresh challenge. */
const MAX_STALE_RESENDS = 2

/** The header a retried admin request carries its proof in. */
export const STEP_UP_HEADER = 'x-tracon-step-up'

/** Confirms an admin action with a passkey and returns the proof; installed
    by the step-up prompt. With none installed a refusal is just an error. */
type StepUpHandler = (stepUp: StepUp, message: string) => Promise<string>
let stepUpHandler: StepUpHandler | null = null
export function setStepUpHandler(handler: StepUpHandler | null): void {
  stepUpHandler = handler
}

interface ErrorBody {
  error?: { message?: string; fields?: AnswerProblem[]; kind?: string; reason?: string }
  work_item_id?: string
  step_up?: StepUp
}

/** One enrolled passkey, as the node lists it. */
export interface PasskeyInfo {
  id: string
  label: string
  sign_count: number
  backup_eligible: boolean
  backup_state: boolean
  /** A JSON array of transport hints, as the browser reported them. */
  transports: string | null
  created_ms: number
  last_used_ms: number | null
}

export interface PasskeyList {
  passkeys: PasskeyInfo[]
  /** At the mesh's home a passkey confirms on every node; elsewhere, only
      on this one. */
  kind?: 'home' | 'node'
  /** Whether a passkey enrolled at the mesh's home also confirms here. */
  home_confirms?: boolean
  local: boolean
  relying_party: { id: string; origin: string } | null
  /** Why passkeys cannot be used on this node, when they cannot. */
  unavailable: string | null
  enrollment: { open: boolean; closes_ms: number | null }
}

/** What to say about a failed response that carried no JSON error. A proxy
    in front of the node (a Cloudflare 504, say) answers with a whole HTML
    page, which is no message: name the status and the page's title instead. */
export function failureText(status: number, statusText: string, text: string): string {
  const body = text.trim()
  if (!body) return `${status} ${statusText}`.trim()
  if (/^<(!doctype|html|head|body)\b/i.test(body) || /<\/html>\s*$/i.test(body)) {
    const title = body.match(/<title[^>]*>([\s\S]*?)<\/title>/i)?.[1]?.replace(/\s+/g, ' ').trim()
    const what = title || `${status} ${statusText}`.trim()
    return `the node did not answer (${what}); try again in a moment`
  }
  return body.length > 300 ? `${body.slice(0, 300)}…` : body
}

export async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  // Serialized once: a retry after a passkey confirmation must send the very
  // bytes the confirmation was bound to.
  const payload = body !== undefined ? JSON.stringify(body) : undefined
  let proof: string | undefined
  let resent = 0
  for (let attempt = 0; ; attempt++) {
    const headers: Record<string, string> = {}
    if (payload !== undefined) headers['content-type'] = 'application/json'
    if (proof) headers[STEP_UP_HEADER] = proof
    const res = await fetch(path, {
      method,
      headers: Object.keys(headers).length ? headers : undefined,
      body: payload,
    })
    const text = await res.text()
    // Not every failure body is JSON: axum's extractors reject with plain text.
    let json: ErrorBody | null = null
    try {
      json = text ? JSON.parse(text) : null
    } catch {
      json = null
    }
    if (res.ok) return json as T
    const message = json?.error?.message ?? failureText(res.status, res.statusText, text)
    // An admin action off the node's machine: confirm it, then send the same
    // request once more. A refusal of a confirmed request is reported, not
    // prompted again; only a request re-sent for a fresh challenge is.
    if (
      res.status === 403 &&
      json?.error?.kind === 'step_up_required' &&
      json.step_up &&
      proof === undefined &&
      (attempt === 0 || resent > 0) &&
      stepUpHandler
    ) {
      try {
        proof = await stepUpHandler(json.step_up, message)
      } catch (err) {
        if (!(err instanceof StaleChallenge) || resent >= MAX_STALE_RESENDS) throw err
        resent++
        proof = undefined
      }
      continue
    }
    const fields = Array.isArray(json?.error?.fields) ? json.error.fields : undefined
    throw new ApiError(res.status, message, json?.work_item_id, fields, json?.error?.kind, json?.error?.reason)
  }
}

async function upload<T>(path: string, body: FormData): Promise<T> {
  const res = await fetch(path, { method: 'POST', body })
  const text = await res.text()
  let json: { error?: { message?: string } } | null = null
  try {
    json = text ? JSON.parse(text) : null
  } catch {
    json = null
  }
  if (!res.ok) throw new ApiError(res.status, json?.error?.message ?? failureText(res.status, res.statusText, text))
  return json as T
}

/** The body of an answer to a card, as the node reads it. */
export function answerBody(
  optionId: string,
  args: Record<string, unknown> | undefined,
  said: { reason?: string; notes?: string; argumentsHash?: string; previewHash?: string },
) {
  return {
    option_id: optionId,
    arguments: args,
    reason: said.reason,
    notes: said.notes,
    arguments_hash: said.argumentsHash,
    preview_hash: said.previewHash,
  }
}

/**
 * Where `path` (`/api/...`) runs on `node`: this node's own route when `node`
 * is empty, or the peer's, run there over the mesh (`/api/nodes/{id}/admin/...`).
 * A peer answers any mesh member's read, runs a write only with the operator's
 * word for it (signed by the operator key, here or at the mesh's home), runs
 * no other node's route or browser sign-in route, and takes no query. A write is
 * confirmed with a prompt naming the peer.
 */
export function nodePath(node: string | undefined, path: string): string {
  if (!node) return path
  return `/api/nodes/${encodeURIComponent(node)}/admin/${path.replace(/^\/api\//, '')}`
}

export const api = {
  login: (token: string) => call<{ ok: boolean }>('POST', '/api/login', { token }),
  logout: () => call<{ ok: boolean }>('POST', '/api/logout'),
  node: () => call<NodeInfo>('GET', '/api/node'),
  nodes: () => call<NodeInfo[]>('GET', '/api/nodes'),
  mesh: () => call<MeshState>('GET', '/api/mesh'),
  awake: () => call<AwakeState>('GET', '/api/awake'),
  // `node`, where a function takes one, is a peer to run it on (`nodePath`);
  // empty is this node.
  restartStatus: (node = '') => call<RestartStatus>('GET', nodePath(node, '/api/restart')),
  restart: (mode: RestartMode, expected_hash: string, confirm = false, node = '') =>
    call<RestartStatus>('POST', nodePath(node, '/api/admin/restart'), { mode, expected_hash, confirm }),
  cancelRestart: (node = '') => call<RestartStatus>('DELETE', nodePath(node, '/api/admin/restart')),
  channels: (node = '') => call<ChannelInfo[]>('GET', nodePath(node, '/api/channels')),
  /** Optional hub aggregate; never substitutes for this node's local metrics. */
  hubRollups: (channel: string) =>
    call<HubRollups>('GET', `/api/mesh/rollups?channel=${encodeURIComponent(channel)}`),
  /** Shared channel rules: save locally, then report whether distribution was queued. */
  putChannelBindings: (name: string, patch: Record<string, unknown>, node = '') =>
    call<{
      name: string
      bindings: Record<string, unknown>
      handed_to: number | null
      delivery: { state: 'local' | 'queued' | 'failed'; handed_to: number | null; error: string | null }
      /** Why the embedding model just chosen did not answer this node. */
      embedding_error?: string | null
    }>('PUT', nodePath(node, `/api/channels/${encodeURIComponent(name)}/bindings`), patch),
  channelEmbedding: (name: string) =>
    call<ChannelEmbedding>('GET', `/api/channels/${encodeURIComponent(name)}/embedding`),
  authorityGrants: (node = '') =>
    call<{ policy: { version: number; rules: PolicyRule[]; trusted: boolean }; grants: AuthorityGrant[] }>(
      'GET',
      nodePath(node, '/api/authority/grants'),
    ),
  // Push: this node pushes to the phones subscribed here.
  createAuthorityGrant: (grant: Omit<AuthorityGrant, 'id' | 'revoked_ms' | 'created_ms'>, node = '') =>
    call<AuthorityGrant>('POST', nodePath(node, '/api/authority/grants'), grant),
  revokeAuthorityGrant: (id: string, node = '') =>
    call<{ revoked: string }>('DELETE', nodePath(node, `/api/authority/grants/${encodeURIComponent(id)}`)),
  exportTransfer: (body: {
    candidate_id: string
    context?: { documents?: string[]; memories?: string[]; note?: string }
    destination_node?: string
    delivery?: 'portable' | 'mesh'
    /** `move` takes the candidate's session over and closes it once the receiver imports. */
    intent?: 'handoff' | 'move'
    /** A move sends the session's whole log and transcript with its handoff (capped, redacted). */
    send_transcript?: boolean
  }) =>
    call<{ delivery: 'portable' | 'mesh_queued'; transfer: CandidateTransfer; note: string }>(
      'POST',
      '/api/transfers',
      body,
    ),
  /** Fork a session: a new one on a branch of its own from its branch and
   * context, here or on another node of its channel; the source carries on. */
  forkSession: (id: string, body: ForkRequest) =>
    call<ForkResult>('POST', `/api/sessions/${encodeURIComponent(id)}/fork`, body),
  stageTransfer: (transfer: CandidateTransfer) =>
    call<TransferStage>('POST', '/api/transfers/stage', { transfer }),
  /** Operator keys offered this node (or `node`), which pins none yet. */
  pinOffers: (node = '') => call<PinOffers>('GET', nodePath(node, '/api/operator-key/pin-offers')),
  /** Pin the offered key, with this node's own passkey, once its fingerprint was compared. */
  acceptPin: (body: { from: string; identity: string; compared: true }) =>
    call<{ fingerprint: string; policy_version: number }>('POST', '/api/admin/operator-key/accept-pin', body),
  /** Forget an offer; it grants nothing, so a peer may send it. */
  rejectPin: (from: string, node = '') =>
    call<{ from: string; rejected: boolean }>('POST', nodePath(node, '/api/admin/operator-key/reject-pin'), { from }),
  /** Staged packages waiting for you to import them, on this node or (`node`) a peer. */
  waitingTransfers: (node = '') =>
    call<{ transfers: TransferWaiting[] }>('GET', nodePath(node, '/api/transfers/waiting')),
  /** Off the home queue; the package stays staged in the Import panel. */
  dismissTransfer: (id: string, node = '') =>
    call<void>('POST', nodePath(node, `/api/transfers/${encodeURIComponent(id)}/dismiss`)),
  /** Staged transfers on this node, or (`node`) on a peer. */
  transfers: (node = '') => call<{ transfers: TransferInboxItem[] }>('GET', nodePath(node, '/api/transfers')),
  importTransfer: (
    id: string,
    body: { confirm: true; model?: string; budget_tokens?: number; branch?: string },
    node = '',
  ) => call<TransferImport>('POST', nodePath(node, `/api/transfers/${encodeURIComponent(id)}/import`), body),
  pushKey: () => call<{ key: string }>('GET', '/api/push/key'),
  /** `not_sending` is why the node sends no pushes at all, when it sends none. */
  pushDevices: () => call<{ devices: PushDevice[]; not_sending: string | null }>('GET', '/api/push/subscriptions'),
  putPushSubscription: (sub: unknown) => call<{ id: string }>('POST', '/api/push/subscriptions', sub),
  deletePushSubscription: (id: string) => call<void>('DELETE', `/api/push/subscriptions/${id}`),
  deletePushSubscriptionByEndpoint: (endpoint: string) =>
    call<void>('DELETE', '/api/push/subscriptions', { endpoint }),
  testPush: () =>
    call<{ sent: { id: string; outcome: string; service_accepted: boolean }[]; not_sending: string | null }>(
      'POST',
      '/api/push/test',
      {},
    ),
  queue: () => call<Queue>('GET', '/api/queue'),
  recentRepos: () =>
    call<{ repos: RecentRepo[]; managed: ManagedRepo[] }>('GET', '/api/repos/recent'),
  /** A managed repository's forge branches as its clone last fetched them, the default first. */
  repoNeeds: (repo: string) => call<RepoNeeds>('GET', `/api/repos/needs?${new URLSearchParams({ repo })}`),
  repoBranches: (repo: string) =>
    call<{ default: string; branches: string[] }>('GET', `/api/repos/branches?${new URLSearchParams({ repo })}`),
  forgeRepos: (channel: string, forge?: string, cursor?: string) => {
    const query = new URLSearchParams({ channel })
    if (forge) query.set('forge', forge)
    if (cursor) query.set('cursor', cursor)
    return call<{ forges: ForgeList[] }>('GET', `/api/forge/repos?${query}`)
  },
  importWorkspace: (files: FileList | File[]) => {
    const form = new FormData()
    for (const file of Array.from(files)) {
      const relative = (file as File & { webkitRelativePath?: string }).webkitRelativePath || file.name
      form.append('files', file, relative)
    }
    return upload<{ workspace_id: string; files: number }>('/api/workspaces/import', form)
  },
  sessions: () => call<Session[]>('GET', '/api/sessions'),
  session: (id: string) =>
    call<{
      session: Session
      waiting: unknown[]
      questions: OperatorQuestion[]
      usage: SessionUsage
      /** How current the node's copy of its work is: null for an external
          session or mounted files. Absent from an older node. */
      files_sync?: FilesSync | null
      ceiling: Ceiling
      /** Absent from a node that predates exhaustion policies. */
      exhaustion?: SessionExhaustion | null
      /** Set while it waits for a new sign-in. Absent from an older node. */
      sign_in_wait?: SignInWait | null
      setup_rebuild?: SetupRebuild | null
      /** Absent from a node that predates `show_work`. */
      shown_work?: ShownWork[]
      summary?: ReviewSummary | null
      /** The plan it wrote. Absent from older nodes. */
      plan?: SessionPlan | null
      /** What this session's reviews put on the forge. Absent from older nodes. */
      publications?: { review_id: string; url: string }[]
      /** The repositories it reads beside its own. Absent from older nodes. */
      also_read?: AlsoRead[]
    }>('GET', `/api/sessions/${id}`),
  /** What a new session on `repo` reads beside it by default: its `[[repo]]` entry's `also_read`. */
  alsoReadDefault: (repo: string) =>
    call<{ also_read: string[] }>('GET', `/api/repos/also-read?repo=${encodeURIComponent(repo)}`),
  /** What preparing `repo` would do and what in it the node would not do. */
  preparationPreview: (repo: string) =>
    call<PreparationPreview>('GET', `/api/preparation?repo=${encodeURIComponent(repo)}`),
  /** What investigating, verifying and publishing from `repo` would lack. */
  readiness: (channel: string, repo: string, workItem?: string | null) =>
    call<RepoReadiness>(
      'GET',
      `/api/readiness?channel=${encodeURIComponent(channel)}&repo=${encodeURIComponent(repo)}${
        workItem ? `&work_item=${encodeURIComponent(workItem)}` : ''
      }`,
    ),
  // Page through the whole history: a long session has more events than one
  // request returns, and stopping at a fixed cap would show the oldest events
  // with a gap before the live tail.
  events: async (id: string): Promise<Event[]> => {
    const limit = 1000
    const all: Event[] = []
    let after = 0
    for (;;) {
      const batch = await call<Event[]>(
        'GET',
        `/api/sessions/${id}/events?after=${after}&limit=${limit}`,
      )
      all.push(...batch)
      if (batch.length < limit) break
      after = batch[batch.length - 1].seq
    }
    return all
  },
  createSession: (spec: {
    channel: string
    /** Empty, or left out, for a coordinator. */
    repo_path?: string
    workspace_id?: string
    branch?: string
    base?: string
    work_item_id?: string
    model?: string
    budget_tokens?: number
    initial_prompt?: string
    node_id?: string
    /** One runtime the node offers; absent lets its placement rules decide. */
    execute_on?: string
    phase?: 'plan' | 'execute' | 'coordinator'
    harness?: string
    /** The https page the work came from, kept on the session and what continues it. */
    origin?: string
    /** A coordinator's: what the sessions it starts may spend between them. */
    sessions_budget_tokens?: number
    /** Other repositories it reads, by forge identity; absent takes its repository's default. */
    also_read?: string[]
    /** The caller's id for this start: sent again with the same id after
        an `outcome_unknown` 504, the node answers with the session the
        first made rather than starting a second. */
    request_id?: string
  }) => call<Session>('POST', '/api/sessions', spec),
  /** Continue an ended or suspended session from its workspace: in place where a restart, an
   *  exhausted provider or a dead harness cut it off, else a new session on its workspace, branch
   *  and task. After a written plan, that new session executes it. `execute_on` picks a runtime. */
  continueSession: (id: string, body?: { model?: string; harness?: string; execute_on?: string }) =>
    call<Session>('POST', `/api/sessions/${id}/continue`, body),
  /** What a task, or a session's task or lineage, is linked to. */
  workLinks: (id: string) => call<WorkLinks>('GET', `/api/work/${id}/links`),
  sessionLinks: (id: string) => call<WorkLinks>('GET', `/api/sessions/${id}/links`),
  /** Close the task, whatever its state: the item closes and any session holding it ends. */
  closeTask: (id: string) => call<WorkItem>('POST', `/api/work/${id}/close`),
  /** One prompt: the work item and the session that starts on it. */
  compose: (c: {
    channel: string
    title: string
    body?: string
    repo_path: string
    workspace_id?: string
    branch?: string
    base?: string
    phase?: 'plan' | 'execute'
    model?: string
    budget_tokens?: number
    node_id?: string
    /** One runtime the node offers; absent lets its placement rules decide. */
    execute_on?: string
    harness?: string
    origin?: string
  }) => call<{ work: WorkView; session: Session }>('POST', '/api/compose', c),
  /** Put an ended session away, or bring it back. Nothing is deleted. */
  archiveSession: (id: string) => call<Session>('POST', `/api/sessions/${id}/archive`),
  unarchiveSession: (id: string) => call<Session>('POST', `/api/sessions/${id}/unarchive`),
  archiveEnded: () => call<{ archived: number }>('POST', '/api/sessions/archive-ended'),
  /** Runtime storage whose owner is over; removed only with `apply`. Loopback only. */
  /** What the serving node holds, kind by kind, and where each is deleted. */
  data: () => call<DataInventory>('GET', '/api/maintenance/data'),
  /** Each repository's persistent volume for a catalogue service. */
  serviceVolumes: () => call<{ volumes: ServiceVolume[] }>('GET', '/api/maintenance/service-volumes'),
  /** Remove a repository's data for one service; its next session starts it empty. Loopback only. */
  resetServiceVolume: (volume: string) =>
    call<{ reset: string; repo: string; service: string }>('POST', '/api/maintenance/service-volumes/reset', { volume }),
  plugins: (node = '') => call<{ plugins: PluginSummary[] }>('GET', nodePath(node, '/api/plugins')),
  /** The last lines a plugin's instance on `channel` wrote. */
  pluginLogs: (name: string, channel: string, lines = 200) =>
    call<{ lines: string[] }>(
      'GET',
      `/api/plugins/${encodeURIComponent(name)}/logs?channel=${encodeURIComponent(channel)}&lines=${lines}`,
    ),
  /** Open a plugin's UI for `channel` (the node's default when empty): a fresh capability URL to frame. */
  pluginUi: (name: string, channel: string) =>
    call<PluginUiOpen>('POST', `/api/plugins/${encodeURIComponent(name)}/ui`, channel ? { channel } : {}),
  /** How a page opened with `token` stands: whether the owner it relays to dropped. */
  pluginUiStanding: (name: string, token: string) =>
    call<{ relay: string | null; dropped: boolean }>(
      'GET',
      `/api/plugins/${encodeURIComponent(name)}/ui/${encodeURIComponent(token)}`,
    ),
  /** Start a plugin's instance afresh, its backoff cleared; answered once ready or failed. */
  pluginRestart: (name: string, channel: string, node = '') =>
    call<{ instance: PluginInstance; error?: string }>(
      'POST',
      nodePath(node, `/api/plugins/${encodeURIComponent(name)}/restart`),
      { channel },
    ),
  /** Fetch a plugin's latest release and raise its update card on `channel`
      (the node's default when empty), unless the active build is it already.
      Nothing is installed until the card is allowed. */
  pluginUpdate: (name: string, channel: string, node = '') =>
    call<PluginOffered>(
      'POST',
      nodePath(node, `/api/plugins/${encodeURIComponent(name)}/update`),
      channel ? { channel } : {},
    ),
  /** Make a plugin's previous build active again, with no card: an admin action. */
  pluginRollback: (name: string, node = '') =>
    call<{ active: PluginBuild; previous: PluginBuild }>(
      'POST',
      nodePath(node, `/api/plugins/${encodeURIComponent(name)}/rollback`),
    ),
  mcpServers: (refresh = false) =>
    call<{ servers: McpServerStatus[] }>('GET', `/api/mcp-servers${refresh ? '?refresh=true' : ''}`),
  /** `builder`: the image builder's cache is reclaimed too; it is listed either way. */
  storageSweep: (apply: boolean, caches: boolean, builder = false) =>
    call<{ applied: boolean; items: StorageItem[] } & StorageScheduled>('POST', '/api/maintenance/storage', {
      apply,
      caches,
      builder,
    }),
  /** The sweep on the node's timer (`[gc]`): its last run and its next. */
  storageSchedule: () => call<StorageScheduled>('GET', '/api/maintenance/storage'),
  /** A channel keeps its work and takes no new sessions. */
  archiveChannel: (name: string) => api.putChannelBindings(name, { archived: Date.now() }),
  unarchiveChannel: (name: string) => api.putChannelBindings(name, { archived: null }),
  /** Forget an archived channel on this node; its sessions and work stay in history. */
  deleteChannel: (name: string) => call<{ deleted: string }>('DELETE', `/api/channels/${encodeURIComponent(name)}`),
  /** Sent now, or held (`queued`): for the agent while its turn runs (`message_id`), or on
   *  this node until an unreachable owner returns (`owner`). */
  prompt: (id: string, text: string, attachments: AttachmentUpload[] = []) =>
    call<{ queued: boolean; message_id?: string; owner?: string; attachments?: StagedAttachment[] }>(
      'POST',
      `/api/sessions/${id}/prompt`,
      attachments.length ? { text, attachments } : { text },
    ),
  /** Whether a session that ended or was suspended can be asked again in its own conversation. */
  askable: (id: string) => call<Askable>('GET', `/api/sessions/${id}/ask`),
  /** Ask it: the same session, its harness started again in its own conversation. */
  ask: (id: string, text: string, attachments: AttachmentUpload[] = []) =>
    call<Session>('POST', `/api/sessions/${id}/ask`, attachments.length ? { text, attachments } : { text }),
  /** Compact its conversation with the harness's own compaction; an ended one is reopened for it. */
  compact: (id: string) => call<void>('POST', `/api/sessions/${id}/compact`),
  /** The sessions this one started, with the budget a coordinator's sessions share. */
  startedSessions: (id: string) => call<StartedSessions>('GET', `/api/sessions/${id}/started`),
  /** Who started each session an agent started, for grouping a coordinator's under it. */
  sessionStarters: () => call<{ starters: SessionStarter[] }>('GET', '/api/session-starters'),
  /** The senders whose `session_message` this session refuses. */
  sessionMutes: (id: string) => call<{ mutes: SenderMute[] }>('GET', `/api/sessions/${id}/mutes`),
  /** Mute a sender of messages to this session, or lift the mute. */
  muteSender: (id: string, sender: string, label: string | null, muted: boolean) =>
    call<{ mutes: SenderMute[] }>('POST', `/api/sessions/${id}/mutes`, { sender, label, muted }),
  /** The operator's message to one of a session's sub-agents: one at work reads it with its next result, an idle one starts again on it. */
  subagentMessage: (id: string, subagent: string, text: string) =>
    call<void>('POST', `/api/sessions/${id}/subagents/${encodeURIComponent(subagent)}/message`, { text }),
  /** Stop one of a session's sub-agents, and nothing else of the session. */
  subagentStop: (id: string, subagent: string) =>
    call<void>('POST', `/api/sessions/${id}/subagents/${encodeURIComponent(subagent)}/stop`),
  /** What the session saved before each compaction and restart of its harness, oldest first. */
  savedContexts: (id: string) => call<{ saves: SavedContextManifest[] }>('GET', `/api/sessions/${id}/saved`),
  /** One save: its full-text conversation and the files it holds. */
  savedContext: (id: string, index: number) => call<SavedContext>('GET', `/api/sessions/${id}/saved/${index}`),
  pause: (id: string, reason?: string) => call<void>('POST', `/api/sessions/${id}/pause`, { reason }),
  resume: (id: string, reason?: string) => call<void>('POST', `/api/sessions/${id}/resume`, { reason }),
  /** A session's token budget, 0 for none; one held at its budget carries on. */
  setBudget: (id: string, budgetTokens: number) =>
    call<void>('POST', `/api/sessions/${id}/budget`, { budget_tokens: budgetTokens }),
  stop: (id: string) => call<void>('POST', `/api/sessions/${id}/stop`),
  /** Refuse every external harness on a channel until started again. */
  externalStop: (channel: string, node = '') =>
    call<void>('POST', nodePath(node, `/api/external/${encodeURIComponent(channel)}/stop`)),
  externalStart: (channel: string, node = '') =>
    call<void>('POST', nodePath(node, `/api/external/${encodeURIComponent(channel)}/start`)),
  external: (node = '') => call<ExternalView>('GET', nodePath(node, '/api/external')),
  /** Agents through `[remote]` gateways, and where they are stopped. */
  remote: (node = '') => call<RemoteView>('GET', nodePath(node, '/api/remote')),
  /** Refuse every remote agent on a channel until started again; external harnesses are left as they are. */
  remoteStop: (channel: string, node = '') =>
    call<void>('POST', nodePath(node, `/api/remote/${encodeURIComponent(channel)}/stop`)),
  remoteStart: (channel: string, node = '') =>
    call<void>('POST', nodePath(node, `/api/remote/${encodeURIComponent(channel)}/start`)),
  externalEvents: (channel: string, after = 0) =>
    call<{ events: ExternalEvent[] }>(
      'GET',
      `/api/external/${encodeURIComponent(channel)}/events?after=${after}`,
    ),
  reviewDraft: (id: string) => call<{ draft: ReviewDraft | null }>('GET', `/api/reviews/${id}/draft`),
  /** Save on top of `baseVersion`; throws `ReviewDraftConflict` when another device got there first. */
  saveReviewDraft: async (
    id: string,
    body: { base_version: number; revision_id?: string; draft: ReviewDraftFields },
  ): Promise<{ version: number; updated_ms: number }> => {
    const res = await fetch(`/api/reviews/${id}/draft`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    })
    const text = await res.text()
    let json: { error?: { message?: string }; draft?: ReviewDraft | null; version?: number; updated_ms?: number } | null =
      null
    try {
      json = text ? JSON.parse(text) : null
    } catch {
      json = null
    }
    if (res.status === 409) throw new ReviewDraftConflict(json?.draft ?? null)
    if (!res.ok) throw new ApiError(res.status, json?.error?.message ?? failureText(res.status, res.statusText, text))
    return { version: json?.version ?? 0, updated_ms: json?.updated_ms ?? 0 }
  },
  saveDraft: (id: string, text: string) => call<void>('PUT', `/api/sessions/${id}/draft`, { text }),
  /** The unsent prompt the node is holding for this session. */
  draft: (id: string) =>
    call<{ text: string; updated_ms: number | null }>('GET', `/api/sessions/${id}/draft`),
  review: (id: string) => call<ReviewDetails>('GET', `/api/reviews/${id}`),
  reviewForge: (id: string) => call<ReviewForge>('GET', `/api/reviews/${id}/forge`),
  /** A page of decided reviews, newest first (`historyQuery` builds the query). */
  reviewHistory: (query: string) => call<ReviewHistoryPage>('GET', `/api/reviews?${query}`),
  /** One reviewed file as it was submitted, for the diff editor. */
  reviewFile: (id: string, path: string) =>
    call<{ path: string; text: string | null }>(
      'GET',
      `/api/reviews/${id}/file?path=${encodeURIComponent(path)}`,
    ),
  /**
   * One reviewed file whole on both sides, as the latest revision pinned it
   * (or, with `from`, as an earlier revision's commit had it), for showing
   * the lines a hunk leaves out. A side that cannot be read is null, with why.
   */
  reviewContext: (id: string, path: string, from?: string) =>
    call<{
      path: string
      base: { text: string | null; why: string | null }
      head: { text: string | null; why: string | null }
    }>(
      'GET',
      `/api/reviews/${id}/context?path=${encodeURIComponent(path)}${from ? `&from=${encodeURIComponent(from)}` : ''}`,
    ),
  decideReview: (
    id: string,
    verdict: {
      verdict: 'approve' | 'reject' | 'revise'
      reason?: string
      title?: string
      body?: string
      patch?: string
      /** The commit the operator was reading. The node refuses the verdict if
       * the review has moved to a newer revision since. */
      head_sha?: string
      /** The revision this screen was showing. What the verdict is actually
       * bound to: a resubmission may carry the same commit with different
       * requirements or prose, and the node compares this as it records the
       * decision. */
      revision_id?: string
      /** With approve: what goes to the forge, as the operator left it. */
      outputs?: ReviewOutputs
      /** With approve, under `[review] generated_details`: the operator's
       * opener. The node composes the published description from it. */
      opener?: string
    },
  ) => call<{ state: string; published?: string }>('POST', `/api/reviews/${id}/verdict`, verdict),
  /** The exact text an approval with these edits would publish, composed
   * by the node as the approval composes it; nothing is sent to the forge. */
  reviewOutgoing: (id: string, asked: OutgoingAsked) =>
    call<Outgoing>('POST', `/api/reviews/${id}/outgoing`, asked),
  /** Open a review thread: general, on a file, or on a line or range of the revision shown. */
  createReviewThread: (id: string, body: ReturnType<typeof createBody>) =>
    call<{ threads: ReviewThread[] }>('POST', `/api/reviews/${id}/threads`, body),
  replyToReviewThread: (id: string, thread: string, body: string) =>
    call<{ threads: ReviewThread[] }>('POST', `/api/reviews/${id}/threads/${thread}/replies`, { body }),
  resolveReviewThread: (id: string, thread: string) =>
    call<{ threads: ReviewThread[] }>('POST', `/api/reviews/${id}/threads/${thread}/resolve`),
  reopenReviewThread: (id: string, thread: string) =>
    call<{ threads: ReviewThread[] }>('POST', `/api/reviews/${id}/threads/${thread}/reopen`),
  /** Retry a publication exactly as it was approved: the node reads the
   * title, body and outputs back from its journal, so nothing new is sent. */
  recoverPublication: (id: string, publicationId: string) =>
    call<{ state: string; published?: string }>('POST', `/api/reviews/${id}/publication/recover`, {
      publication_id: publicationId,
    }),
  /** Record that a publication stopped after its push was finished by hand
   * at `change` (its web address or number). The node asks the forge and
   * refuses a change that is not exactly this publication's. An admin action. */
  reconcilePublication: (id: string, publicationId: string, change: string, node = '') =>
    call<{ state: string; published?: string }>('POST', nodePath(node, `/api/reviews/${encodeURIComponent(id)}/publication/reconcile`), {
      publication_id: publicationId,
      change,
    }),
  releaseReview: (id: string) => call<void>('POST', `/api/reviews/${id}/release`),
  /** Keep watching a peer's review while its page is open; false once no watch is held. */
  watchReview: (id: string) => call<{ watching: boolean }>('POST', `/api/reviews/${id}/watch`),
  stopFollowUp: (id: string, stop: boolean) => call<FollowUp>('POST', `/api/reviews/${id}/follow-up`, { stop }),
  /** Mark the change a review updates ready for review, or turn it back
      into a draft: on this node, or (`node`) on the peer that owns it. */
  markReviewReady: (id: string, ready: boolean, node = '') =>
    call<{ change_draft: ChangeDraft | null }>('POST', nodePath(node, `/api/reviews/${encodeURIComponent(id)}/ready`), { ready }),
  /** Start a fresh review session on a review: an admin action. On a peer's
   * review, the node that owns it starts one, refused once it holds a newer
   * revision than `revisionId`, the one the operator was reading. */
  startReviewer: (id: string, revisionId?: string) =>
    call<{ state: string; session_id: string }>(
      'POST',
      `/api/reviews/${id}/review-session`,
      revisionId ? { revision_id: revisionId } : undefined,
    ),
  /** What became of a review's reviewer, without the rest of the review: what the page polls while one runs. */
  reviewSession: (id: string) =>
    call<{
      state: string
      review_session_id: string | null
      ai_verdict_json: string | null
      review_session_reason: string | null
      review_session_starting: boolean
      reviewer: ReviewerView | null
    }>('GET', `/api/reviews/${id}/review-session`),
  /**
   * `reason` goes back with a rejection, `notes` with a request for changes.
   * `argumentsHash` names the call as it was read: an approval that no longer
   * holds those arguments is not decided (409). `previewHash` names the
   * plugin preview the card showed, so the answer applies only while the
   * node keeps that preview.
   */
  answer: (
    permissionId: string,
    optionId: string,
    args?: Record<string, unknown>,
    said: { reason?: string; notes?: string; argumentsHash?: string; previewHash?: string } = {},
  ) =>
    call<void>('POST', `/api/permissions/${permissionId}/answer`, answerBody(optionId, args, said)),
  /** Reading an approval claims it, as opening a review does. */
  /** An approval's page, read from this node, or (`node`) from the peer that
      holds it: reading it there is what asks its plugin's preview, which
      the peer's Allow is then held to (#1299). */
  approval: (id: string, node = '') =>
    call<ApprovalDetails>('GET', nodePath(node, `/api/approvals/${encodeURIComponent(id)}`)),
  releaseApproval: (id: string) => call<void>('POST', `/api/approvals/${id}/release`),
  /** `text` in the approval's plugin format, rendered as Markdown by the plugin that owns it. */
  renderApproval: (id: string, text: string) =>
    call<{ markdown: string }>('POST', `/api/approvals/${id}/render`, { text }),
  /**
   * The plugin's preview of the call as the operator edited it, which an
   * answer is then bound to in place of the card's first. Empty for a call
   * no plugin previews.
   */
  previewApproval: (id: string, args: Record<string, unknown>) =>
    call<Pick<ApprovalDetails, 'preview' | 'allow_blocked' | 'plugin'>>('POST', `/api/approvals/${id}/preview`, { arguments: args }),
  // Documents: read by slug, search by content, edit with the hash last read.
  docs: (channel?: string, kind?: string, archived = false) => {
    const q = new URLSearchParams()
    if (channel) q.set('channel', channel)
    if (kind) q.set('kind', kind)
    if (archived) q.set('archived', 'true')
    const s = q.toString()
    return call<{ docs: Document[] }>('GET', `/api/docs${s ? `?${s}` : ''}`)
  },
  searchDocs: (text: string, channel?: string, kind?: string) => {
    const q = new URLSearchParams({ q: text })
    if (channel) q.set('channel', channel)
    if (kind) q.set('kind', kind)
    return call<{ hits: RecallHit[]; text_only?: boolean }>('GET', `/api/docs?${q}`)
  },
  doc: (channel: string, slug: string) => call<Document>('GET', `/api/docs/${channel}/${slug}`),
  docKinds: () => call<{ kinds: DocKindInfo[] }>('GET', '/api/docs/kinds'),
  putDoc: async (
    channel: string,
    slug: string,
    body: string,
    ifMatch?: string,
    archived?: boolean,
    pinned?: boolean,
  ): Promise<Document> => {
    const res = await fetch(`/api/docs/${channel}/${slug}`, {
      method: 'PUT',
      headers: {
        'content-type': 'application/json',
        ...(ifMatch ? { 'if-match': ifMatch } : { 'if-none-match': '*' }),
      },
      body: JSON.stringify({
        body,
        ...(archived === undefined ? {} : { archived }),
        ...(pinned === undefined ? {} : { pinned }),
      }),
    })
    const text = await res.text()
    let json: { error?: { message?: string }; hash?: string; body?: string } | null = null
    try {
      json = text ? JSON.parse(text) : null
    } catch {
      json = null
    }
    if (res.status === 412) throw new DocConflict(json?.hash ?? '', json?.body ?? '')
    if (!res.ok) throw new ApiError(res.status, json?.error?.message ?? failureText(res.status, res.statusText, text))
    return json as unknown as Document
  },
  importHtml: async (
    channel: string,
    slug: string,
    selection: HtmlBundleSelection,
    ifMatch?: string,
  ): Promise<Document> => {
    const body = new FormData()
    body.append('source_name', selection.sourceName)
    body.append('entry_path', selection.entryPath)
    for (const selected of selection.files) body.append('files', selected.file, selected.path)
    const res = await fetch(`/api/docs/${channel}/${slug}/html`, {
      method: 'POST',
      headers: ifMatch ? { 'if-match': ifMatch } : { 'if-none-match': '*' },
      body,
    })
    const text = await res.text()
    let json: { error?: { message?: string }; hash?: string; body?: string } | null = null
    try {
      json = text ? JSON.parse(text) : null
    } catch {
      json = null
    }
    if (res.status === 412) throw new DocConflict(json?.hash ?? '', json?.body ?? '')
    if (!res.ok) throw new ApiError(res.status, json?.error?.message ?? failureText(res.status, res.statusText, text))
    return json as unknown as Document
  },
  previewDoc: (channel: string, slug: string) =>
    call<{ url: string; expires_ms: number }>('POST', `/api/docs/${channel}/${slug}/preview`),
  downloadDoc: async (channel: string, slug: string): Promise<{ blob: Blob; filename: string }> => {
    const res = await fetch(`/api/docs/${channel}/${slug}/download`)
    if (!res.ok) {
      const text = await res.text()
      let message = failureText(res.status, res.statusText, text)
      try {
        message = JSON.parse(text)?.error?.message ?? message
      } catch {
        // Keep the non-JSON response.
      }
      throw new ApiError(res.status, message)
    }
    const disposition = res.headers.get('content-disposition') ?? ''
    const filename = disposition.match(/filename="([^"]+)"/)?.[1] ?? `${slug}.html`
    return { blob: await res.blob(), filename }
  },
  archiveDoc: (channel: string, slug: string, archived: boolean) =>
    call<Document>('PUT', `/api/docs/${channel}/${slug}`, { archived }),
  pinDoc: (channel: string, slug: string, pinned: boolean) =>
    call<Document>('PUT', `/api/docs/${channel}/${slug}`, { pinned }),
  deleteDoc: (channel: string, slug: string) => call<void>('DELETE', `/api/docs/${channel}/${slug}`),
  // Memories: browse a channel's, edit one's body in place, or delete it.
  memories: (channel: string, state?: string) => {
    const q = new URLSearchParams({ channel })
    if (state) q.set('state', state)
    return call<{ memories: Memory[] }>('GET', `/api/memories?${q}`)
  },
  editMemory: (id: string, body: string) => call<{ ok: boolean }>('PATCH', `/api/memories/${id}`, { body }),
  deleteMemory: (id: string) => call<{ ok: boolean }>('DELETE', `/api/memories/${id}`),
  // Promotion batches: read, decide per item, or build tonight's now.
  promotion: (id: string) =>
    call<{ promotion: Promotion; items: PromotionItem[]; verdicts: Record<string, PromotionVerdict> }>(
      'GET',
      `/api/promotions/${id}`,
    ),
  decidePromotion: (id: string, verdicts: Record<string, PromotionVerdict>) =>
    call<{ state: string }>('POST', `/api/promotions/${id}/verdict`, { verdicts }),
  // Providers: connect through the harness's own login, paste the code back.
  credentials: () => call<{ credentials: CredentialSummary[] }>('GET', '/api/credentials'),
  importCredentials: (toml: string) =>
    call<{ imported: string[] }>('POST', '/api/credentials/import', { toml }),
  putForgeCredential: (forge: 'github' | 'gitlab', token: string, channels: string[]) =>
    call<{ saved: string }>('PUT', `/api/credentials/forge/${forge}`, { token, channels }),
  deleteForgeCredential: (forge: 'github' | 'gitlab') =>
    call<{ removed: string }>('DELETE', `/api/credentials/forge/${forge}`),
  createChannel: (name: string) =>
    call<{ name: string; created: boolean; note: string | null }>('POST', '/api/channels', { name }),
  config: () => call<NodeConfig>('GET', '/api/config'),
  /** Typed edits of node.toml, decided against `expectedHash` (a 409 carries
      the hash now). Off the node's machine a passkey confirms it. */
  patchConfig: (expectedHash: string, ops: ConfigOp[]) =>
    call<ConfigPatchResult>('PATCH', '/api/config', { expected_hash: expectedHash, ops }),
  /** A node's node.toml, this one's or a peer's over the mesh, which any
      mesh member reads. */
  nodeConfig: (nodeId: string) =>
    call<PeerNodeConfig>('GET', `/api/nodes/${encodeURIComponent(nodeId)}/config`),
  /** Typed edits of a node's node.toml. For a peer, confirmed here (a
      passkey off this machine, with a prompt naming the peer and the keys)
      and run there only with the operator's word for it; never queued for
      a peer that is away. */
  patchNodeConfig: (nodeId: string, expectedHash: string, ops: ConfigOp[]) =>
    call<ConfigPatchResult>('PATCH', `/api/nodes/${encodeURIComponent(nodeId)}/config`, {
      expected_hash: expectedHash,
      ops,
    }),
  repoEnvironments: (node = '') => call<RepoEnvironments>('GET', nodePath(node, '/api/repos/environments')),
  /** The whole repository table, as `repoEnvironments` lists it: a channel's
      entry is signed as its record (or sent to a node holding the operator
      key, named in `forwarded`), this node's own written to node.toml. */
  saveRepoEnvironments: (entries: RepoEntry[], expectedHash: string) =>
    call<RepoEnvironmentsSaved>('PUT', '/api/repos/environments', { entries, expected_hash: expectedHash }),
  channelPlugins: (channel: string) =>
    call<ChannelPlugins>('GET', `/api/channels/${encodeURIComponent(channel)}/plugins`),
  setPluginOwner: (channel: string, plugin: string, node: string) =>
    call<{ channel: string; plugin: string; owner: string; issued_ms: number }>(
      'PUT',
      `/api/channels/${encodeURIComponent(channel)}/plugins/${encodeURIComponent(plugin)}/owner`,
      { node },
    ),
  /** Repository setups and channel settings waiting for you; empty off a node that holds the operator key. */
  recordsWaiting: () => call<RecordsWaiting>('GET', '/api/records/waiting'),
  channelSettingsWaiting: () => call<{ waiting: WaitingChannelSetting[] }>('GET', '/api/channels/waiting'),
  resolveChannelSetting: (body: { channel: string; key: string; from?: string | null }) =>
    call<{ channel: string; key: string; issued_ms: number | null }>('POST', '/api/channels/waiting/resolve', body),
  resolveRepoWaiting: (body: { repo: string; from?: string | null; channel: string }) =>
    call<{ repo: string; channel: string; issued_ms: number }>('POST', '/api/repos/waiting/resolve', body),
  declineRepoWaiting: (body: { repo: string; from: string }) =>
    call<{ repo: string; from: string; declined: boolean }>('POST', '/api/repos/waiting/decline', body),
  buildRepoEnvironment: (repo: string) =>
    call<{ repo: string; since_ms: number }>('POST', '/api/repos/environments/build', { repo }),
  buildToolsImage: () => call<{ tools: true; since_ms: number }>('POST', '/api/repos/environments/build', { tools: true }),
  schedules: () => call<{ node_id: string; schedules: Schedule[] }>('GET', '/api/schedules'),
  createSchedule: (body: NewSchedule) => call<Schedule>('POST', '/api/schedules', body),
  updateSchedule: (id: string, change: Record<string, unknown>) =>
    call<Schedule>('PATCH', `/api/schedules/${encodeURIComponent(id)}`, change),
  deleteSchedule: (id: string) => call<null>('DELETE', `/api/schedules/${encodeURIComponent(id)}`),
  runSchedule: (id: string) => call<ScheduleRun>('POST', `/api/schedules/${encodeURIComponent(id)}/run`),
  pauseSchedule: (id: string) => call<Schedule>('POST', `/api/schedules/${encodeURIComponent(id)}/pause`),
  resumeSchedule: (id: string) => call<Schedule>('POST', `/api/schedules/${encodeURIComponent(id)}/resume`),
  manifest: (channel: string) =>
    call<ManifestView>('GET', `/api/manifest?channel=${encodeURIComponent(channel)}`),
  importSkill: (channel: string, source: string) =>
    call<{
      name: string
      digest: string
      source: string
      files: string[]
      warnings: string[]
    }>('POST', '/api/manifest/skills', { channel, source }),
  putManifestText: (channel: string, kind: string, name: string, body: string) =>
    call<{ channel: string; name: string }>('PUT', '/api/manifest/text', {
      channel,
      kind,
      name,
      body,
    }),
  removeManifestItem: (channel: string, kind: string, name: string) =>
    call<{ removed: string }>(
      'DELETE',
      `/api/manifest/${kind}/${encodeURIComponent(name)}?channel=${encodeURIComponent(channel)}`,
    ),
  qr: (text: string) => call<{ svg: string }>('POST', '/api/auth/qr', { text }),
  setToken: (tokenHash: string) =>
    call<{ ok: boolean }>('POST', '/api/auth/token', { token_hash: tokenHash }),
  passkeys: () => call<PasskeyList>('GET', '/api/passkeys'),
  /** Begin enrolling a passkey. In a freshly paired session's window this
      needs none; after that it is an admin action. */
  passkeyRegisterOptions: (label: string) =>
    call<{ challenge_id: string; options: CreationOptionsJSON; expires_ms: number }>(
      'POST',
      '/api/passkeys/register/options',
      { label },
    ),
  passkeyRegisterFinish: (challengeId: string, credential: unknown) =>
    call<{ id: string; label: string }>('POST', '/api/passkeys/register/finish', {
      challenge_id: challengeId,
      credential,
    }),
  /** A fresh challenge for an operation whose first one expired. */
  passkeyAssertOptions: (opHash: string) =>
    call<StepUp>('POST', '/api/passkeys/assert/options', { op_hash: opHash }),
  passkeyAssertFinish: (challengeId: string, credential: unknown) =>
    call<{ proof: string; op_hash: string; expires_ms: number }>('POST', '/api/passkeys/assert/finish', {
      challenge_id: challengeId,
      credential,
    }),
  deletePasskey: (id: string) =>
    call<{ removed: string }>('DELETE', `/api/passkeys/${encodeURIComponent(id)}`),
  /** Ask to be signed in by a browser that is (device approval). */
  deviceSignIn: () => call<DeviceStart>('POST', '/api/auth/device'),
  /** Have another browser confirm the admin action whose challenge this is. */
  /** At home: confirm an admin request on another node with a passkey
      enrolled here, for the proof that node takes. */
  meshConfirm: (ask: { target: string; op_hash: string; via?: string; action?: string; summary?: string; own?: boolean }) =>
    call<{ proof: string; origin: string; op_hash: string; target: string }>('POST', '/api/auth/mesh/confirm', ask),
  deviceStepUp: (challengeId: string) =>
    call<DeviceStart>('POST', '/api/auth/device/stepup', { challenge_id: challengeId }),
  /** Poll for a device approval. A sign-in's answer sets this window's
      cookie; a step-up's carries the proof. Throws the RFC 8628 refusals as
      an `ApiError` whose `kind` names them. */
  deviceToken: <T = DeviceProof | { ok: true; kind: 'sign-in' }>(deviceCode: string) =>
    call<T>('POST', '/api/auth/device/token', { device_code: deviceCode }),
  deviceApproval: (id: string) =>
    call<DeviceApprovalView>('GET', `/api/auth/device/approvals/${encodeURIComponent(id)}`),
  /** Approve, with the code the asking window shows typed in: off the node,
      the step-up prompt then asks for the passkey. */
  deviceApprove: (id: string, userCode: string) =>
    call<{ id: string; status: string }>('POST', `/api/auth/device/approvals/${encodeURIComponent(id)}/approve`, {
      user_code: userCode,
    }),
  deviceDeny: (id: string) =>
    call<{ id: string; status: string }>('POST', `/api/auth/device/approvals/${encodeURIComponent(id)}/deny`),
  meshInit: (hubUrl: string) =>
    call<{ hub_url: string; node_id: string; admit_with: string }>('POST', '/api/mesh/init', {
      hub_url: hubUrl,
    }),
  startEnroll: (invitation: string) =>
    call<{ started: boolean }>('POST', '/api/mesh/enroll', { invitation }),
  enrollStatus: () => call<EnrollStatus>('GET', '/api/mesh/enroll'),
  /** Forget the hub; takes effect on restart. The mesh channel stays for the next join. */
  meshUnpair: () => call<{ unpaired: string | null; restart_required: boolean }>('POST', '/api/mesh/unpair'),
  shareCredential: (name: string, to: string) =>
    call<{ shared: string; to: string }>('POST', `/api/credentials/${name}/share`, { to }),
  providers: () => call<ProviderInfo[]>('GET', '/api/providers'),
  /** Register a new provider naming an already-sealed credential (seal it
      first with `importCredentials`). An admin action: a passkey off the
      node's machine. The serving node always: a peer's node.toml is edited
      through `patchNodeConfig`, with the operator's word for it. */
  createProvider: (body: { name: string; upstream: string; shape: string; credential: string; login?: string | null }) =>
    call<{ created: string; restart_required: boolean }>('POST', '/api/providers', body),
  /** Model servers on the serving node's own machine. An admin action, as
      the check below is. */
  findLocalServers: () => call<FoundServers>('POST', '/api/local-server/find'),
  /** List the models at a typed URL. A server that refused or did not answer
      is an answer, with its `error`. */
  checkLocalServer: (upstream: string, key: string) =>
    call<LocalServer>('POST', '/api/local-server/check', key ? { upstream, key } : { upstream }),
  /** Whether `model` on that server embeds: `error` says why not. */
  localServerEmbeds: (upstream: string, key: string, model: string) =>
    call<{ error: string | null }>('POST', '/api/local-server/embeds', key ? { upstream, key, model } : { upstream, model }),
  /** Change the channels one of a provider's sign-ins serves: the one held
      under `signIn`, or the only one when it is empty. */
  setProviderChannels: (name: string, channels: string[], signIn = '') =>
    call<{ name: string; channels: string[] }>(
      'PUT',
      `/api/providers/${name}/channels`,
      signIn ? { channels, sign_in: signIn } : { channels },
    ),
  /** Seal an API key for a provider the serving node runs. Write-only: the
      key never comes back. */
  setProviderKey: (name: string, key: string, channels: string[]) =>
    call<{ name: string; channels: string[] }>('PUT', `/api/providers/${name}/key`, { key, channels }),
  /** Ask this node's harness for its model list again. The probe runs on the
      serving node — a peer's catalogue is refreshed by that peer. */
  refreshModels: (provider?: string, signIn?: string) =>
    call<ModelOption[]>(
      'POST',
      '/api/node/refresh-models',
      provider ? (signIn ? { provider, sign_in: signIn } : { provider }) : undefined,
    ),
  /** Each provider's model list as this node last fetched it, and the merged list. */
  catalogue: () => call<{ providers: Record<string, ProviderCatalogue> }>('GET', '/api/node/catalogue'),
  // Node-scoped provider actions: the serving node runs them itself or seals
  // the command to the owner. On a peer each one is an admin action confirmed
  // here or at the mesh's home, which the peer runs only with the operator's
  // word for it; the pasted code that finishes a confirmed sign-in rides on
  // the connect's confirmation and asks for no second passkey. Automatic callback capture is accepted
  // only when this is the serving node and the request itself arrived on
  // loopback.
  nodeConnectProvider: (
    nodeId: string,
    name: string,
    channels: string[],
    localCallback = false,
    share = true,
    /** Sign in again for the sign-in held under this credential, in its
        place: its own channels and sharing (`channels` should repeat them). */
    replace = '',
  ) =>
    call<ProviderConnectResult>(`POST`, `/api/nodes/${nodeId}/providers/${name}/connect`, {
      channels,
      local_callback: localCallback,
      share,
      ...(replace ? { replace } : {}),
    }),
  nodeProviderCode: (nodeId: string, name: string, code: string) =>
    call<{ ok: boolean }>('POST', `/api/nodes/${nodeId}/providers/${name}/code`, { code }),
  // Questions and issue drafts on this node, or (`node`) on a peer, read
  // and acted on there (`nodePath`).
  operatorQuestions: (node = '') =>
    call<{ questions: OperatorQuestion[] }>('GET', nodePath(node, '/api/operator/questions')),
  /** An answer picks one of the question's choices, says something in the
      operator's own words, or both. */
  answerOperatorQuestion: (id: string, answer: { choice?: string; text?: string }, node = '') =>
    call<{ answered: boolean }>('POST', nodePath(node, `/api/operator/questions/${encodeURIComponent(id)}/answer`), answer),
  cancelOperatorQuestion: (id: string, node = '') =>
    call<{ cancelled: boolean }>('POST', nodePath(node, `/api/operator/questions/${encodeURIComponent(id)}/cancel`)),
  operatorIssues: (node = '') => call<{ issues: OperatorIssue[] }>('GET', nodePath(node, '/api/operator/issues')),
  /** One issue draft, read from the node that holds it. */
  operatorIssue: (id: string, node = '') =>
    call<{ issue: OperatorIssue }>('GET', nodePath(node, `/api/operator/issues/${encodeURIComponent(id)}`)).then((r) => r.issue),
  publishOperatorIssue: (id: string, node = '') =>
    call<{ published: boolean; url: string }>('POST', nodePath(node, `/api/operator/issues/${encodeURIComponent(id)}/publish`)),
  discardOperatorIssue: (id: string, reason?: string, node = '') =>
    call<{ discarded: boolean; state: string; reason: string | null }>(
      'POST',
      nodePath(node, `/api/operator/issues/${encodeURIComponent(id)}/discard`),
      { reason: reason?.trim() || null },
    ),
  reconcileOperatorIssue: (id: string, node = '') =>
    call<{ reconciled: boolean; state: string }>('POST', nodePath(node, `/api/operator/issues/${encodeURIComponent(id)}/reconcile`), {
      confirmed_absent: true,
    }),
  operatorNotifications: () =>
    call<{ notifications: { notification_id: string; expires_ms: number; attempts: { device_id: string; outcome: string }[] }[]; receipt: string }>(
      'GET',
      '/api/operator/notifications',
    ),
  /** Remove the sign-in held under `signIn`, or with none, cancel a sign-in
      in progress or remove the only one. `confirm` goes ahead although
      channels lose the provider (the node refuses otherwise, naming them:
      see `disconnectLoses`). */
  nodeDisconnectProvider: (nodeId: string, name: string, confirm = false, signIn = '') =>
    call<{ ok: boolean }>(
      'POST',
      `/api/nodes/${nodeId}/providers/${name}/disconnect`,
      confirm || signIn ? { ...(confirm ? { confirm } : {}), ...(signIn ? { sign_in: signIn } : {}) } : undefined,
    ),
  // The work ledger.
  work: (channel: string, opts: { project_id?: string; state?: string; q?: string } = {}) => {
    const q = new URLSearchParams({ channel })
    if (opts.project_id) q.set('project_id', opts.project_id)
    if (opts.state) q.set('state', opts.state)
    if (opts.q) q.set('q', opts.q)
    return call<{ items: WorkView[] }>('GET', `/api/work?${q}`)
  },
  /** Every operator name, on one channel or all. */
  names: (channel?: string) =>
    call<{ names: OperatorName[] }>('GET', `/api/names${channel ? `?${new URLSearchParams({ channel })}` : ''}`),
  /** Name a record; an empty name reverts it. 409 names the holder of a name taken. `channel`
      names a launch manifest no session has launched with yet. */
  rename: (kind: NameKind, id: string, name: string, channel?: string) =>
    call<Renamed>('PUT', `/api/names/${encodeURIComponent(kind)}/${encodeURIComponent(id)}`, channel ? { name, channel } : { name }),
  /** Back to the generated name. */
  unname: (kind: NameKind, id: string, channel?: string) =>
    call<Renamed>(
      'DELETE',
      `/api/names/${encodeURIComponent(kind)}/${encodeURIComponent(id)}${channel ? `?${new URLSearchParams({ channel })}` : ''}`,
    ),
  /** What a name, a generated name, an id or a long enough prefix names. */
  resolve: async (kind: NameKind, q: string): Promise<Resolution> => {
    const res = await fetch(`/api/resolve?${new URLSearchParams({ kind, q })}`)
    const body = await res.json().catch(() => null)
    if (res.ok && body?.id) return { found: body as ResolvedRecord }
    if (res.status === 409 && Array.isArray(body?.candidates)) return { candidates: body.candidates as ResolvedRecord[] }
    if (res.status === 404 || res.ok) return {}
    throw new ApiError(res.status, body?.error?.message ?? failureText(res.status, res.statusText, ''))
  },
  /** The channel's projects by name, and how many items have none. */
  projects: (channel: string) =>
    call<{ projects: Project[]; none: { open: number; total: number } }>('GET', `/api/projects?${new URLSearchParams({ channel })}`),
  workItem: (id: string) =>
    call<{
      item: WorkView | null
      sessions: Session[]
      discovered: { id: string; title: string; state: string }[]
    }>('GET', `/api/work/${id}`),
  addWork: (w: { channel: string; title: string; body?: string; deps?: string[]; priority?: number; project_id?: string; discovered_from?: string }) =>
    call<WorkItem>('POST', '/api/work', w),
  /** Only the fields given change; `project_id: null` takes the item out of its project. */
  putWork: (
    id: string,
    patch: {
      title?: string
      body?: string
      deps?: string[]
      priority?: number
      state?: 'open' | 'closed'
      project_id?: string | null
    },
  ) =>
    call<WorkItem>('PUT', `/api/work/${id}`, patch),
  deleteWork: (id: string) => call<void>('DELETE', `/api/work/${id}`),
  /** The newest subscription limit snapshot per channel and provider since `sinceMs`. */
  codexLimits: (sinceMs: number) =>
    call<{ codex_limits?: CodexLimits[] }>('GET', `/api/usage?since_ms=${sinceMs}`).then((d) => d.codex_limits ?? []),
  metrics: (sinceMs?: number) =>
    call<{ since_ms: number; node_id: string; note: string; channels: ChannelMetrics[] }>(
      'GET',
      `/api/metrics${sinceMs ? `?since_ms=${sinceMs}` : ''}`,
    ),
  /** What the gateway counted, grouped; `params` is `usageParams`'s query. */
  usage: (params: URLSearchParams) =>
    call<{ since_ms: number; until_ms: number | null; totals: UsageTotal[] }>('GET', `/api/usage?${params}`),
}

/** Where one saved context downloads as a single JSON document, every file in it. */
export function savedContextExportHref(sessionId: string, index: number): string {
  return `/api/sessions/${encodeURIComponent(sessionId)}/saved/${index}/export`
}
