// The one store. State lives on the node; this is a cache fed by the stream.
// On reconnect everything is refetched and ephemeral state dropped, so a client
// crash costs nothing (the client crash invariant).

import * as push from './push'
import { router } from './router.svelte'
import { api, ApiError } from './api'
import { upsertNode } from './nodes'
import { learnRuntimes } from './runtimes'
import { applyOperatorName, setOperatorNames } from './names'
import { LOADING, refetchOnOpen, settledLoad, type LoadStatus } from './load'
import { applySessionFrame } from './queue'
import { PEER_POLL_EVERY, withPeers } from './interventions'
import { allAnswered, kept, wantsLogin } from './snapshot'
import { loadSeen, saveSeen, settledFrom, type AllowedOutcome } from './allowed-outcome'
import type {
  ChannelInfo,
  Event,
  ExternalEvent,
  Frame,
  AwakeState,
  MeshState,
  RestartStatus,
  NodeInfo,
  OperatorIssue,
  OperatorQuestion,
  Permission,
  ProviderInfo,
  PublicationProgress,
  Schedule,
  Queue,
  Review,
  Session,
  PinCard,
  PinOffers,
  RecordsWaiting,
  TransferWaiting,
} from './types'

const MAX_LIVE_EVENTS = 3000
const RECONNECTED_BANNER_MS = 8000
// Questions and issue drafts have no stream frame of their own, and they are
// part of what waits on the operator: the count in the rail would be wrong
// without them. Polled here rather than on the home screen, so the badge and
// the list it links to are never counting different things.
const INTERVENTION_POLL_MS = 5000
// How long the stream may be down before the interface says so. Opening the
// app, or bringing it back from the background on a phone, always starts with
// the stream down for a moment; that is not a lost connection.
const STREAM_LOST_GRACE_MS = 5000
// Outcomes of allowed calls kept from the stream, newest first.
const MAX_SETTLED = 50

type Snapshot = 'nodes' | 'mesh' | 'channels' | 'queue' | 'sessions' | 'providers'

/** A node's pin offers as cards, each keyed by the member and the offering node. */
function pinCards(d: PinOffers): PinCard[] {
  return d.offers.map((o) => ({ ...o, id: `${d.node_id}:${o.from}`, member: d.node_id, public_origin: d.public_origin }))
}

class Store {
  /** Every node this one knows, itself first. */
  nodes = $state<NodeInfo[]>([])
  /** This node's own questions and issue drafts, and each peer's that this
      node does not mirror, merged into `questions` and `issues`. */
  private ownQuestions: OperatorQuestion[] = []
  private ownIssues: OperatorIssue[] = []
  private peerQuestions = new Map<string, OperatorQuestion[]>()
  private peerIssues = new Map<string, OperatorIssue[]>()
  private ownPins: PinCard[] = []
  private peerPins = new Map<string, PinCard[]>()
  private ownTransfers: TransferWaiting[] = []
  private peerTransfers = new Map<string, TransferWaiting[]>()
  private interventionPolls = 0
  private readingPeers = false
  /** The hub's reachability; null until the first fetch. */
  mesh = $state<MeshState | null>(null)
  /** Whether this node is holding its machine awake for a session. */
  awake = $state<AwakeState | null>(null)
  /** What a restart of this node would change, and one waiting. */
  restart = $state<RestartStatus | null>(null)
  /** Channels this node can start sessions on, and who is bound to each. */
  channels = $state<ChannelInfo[]>([])
  /** Model providers on the serving node and whether each is connected. */
  providers = $state<ProviderInfo[]>([])
  /** Bumped when a document changes anywhere on the mesh; screens refetch on it. */
  docsVersion = $state(0)
  /** Bumped when a work item changes anywhere on the mesh. */
  workVersion = $state(0)
  /** Set briefly after the hub comes back: how many queued items went out. */
  reconnected = $state<number | null>(null)
  queue = $state<Queue>({ waiting: [], reviews: [], promotions: [], running: [], ended: [] })
  /** Questions an agent put to the operator, unanswered. */
  questions = $state<OperatorQuestion[]>([])
  /** Issue drafts awaiting authorization, publication or reconciliation. */
  issues = $state<OperatorIssue[]>([])
  /** Operator keys offered this node or a reachable peer that pins none yet (#1659). */
  pins = $state<(PinCard & { held_by?: string })[]>([])
  /** Channel records waiting for you on this node, which holds the operator key (#1655). */
  records = $state<RecordsWaiting | null>(null)
  /** Staged session packages waiting to be imported, here and on reachable peers (#1654). */
  transfers = $state<(TransferWaiting & { held_by?: string })[]>([])
  /** Schedules kept here and each peer's as last reported (`/api/schedules`). */
  schedules = $state<Schedule[]>([])
  sessions = $state<Map<string, Session>>(new Map())
  /** The latest step of each review's publication attempt this tab heard, by review id. */
  publications = $state<Map<string, PublicationProgress>>(new Map())
  /** A peer's reviews whose owner pushed new detail, by id: when it last did. */
  reviewPushes = $state<Map<string, number>>(new Map())
  /** Persisted events for the session that is open on screen. */
  events = $state<Event[]>([])
  openSession = $state<string | null>(null)
  /** Live text not yet persisted, keyed by messageId. */
  openChunks = $state<Map<string, { kind: string; text: string }>>(new Map())
  /** How allowed calls ended, as the stream said, newest first: the
      approval page waits on these, and the shell toasts one that did not run. */
  settled = $state<AllowedOutcome[]>([])
  /** Not-run outcomes this browser opened: the home feed stops listing them. */
  seenOutcomes = $state<Set<string>>(loadSeen())
  /** Latest ephemeral status per tool call. */
  toolProgress = $state<Map<string, string>>(new Map())
  /** What a running call has printed so far, for a stream that carries it. */
  toolOutput = $state<Map<string, string>>(new Map())
  /**
   * Each snapshot's fetch: loading until it first answers, failed while its
   * latest refetch did. A snapshot that failed keeps its last value, so this
   * is the only place a screen can tell "none" from "could not ask".
   */
  loads = $state<Record<Snapshot, LoadStatus>>({
    nodes: LOADING,
    mesh: LOADING,
    channels: LOADING,
    queue: LOADING,
    sessions: LOADING,
    providers: LOADING,
  })
  /** A refetch is in flight; a retry button waits on it. */
  refetching = $state(false)
  connected = $state(false)
  /** The stream has been down for longer than a reconnect takes: say so. */
  connectionLost = $state(false)
  /** The node wants a login: show the gate rather than an empty interface. */
  authRequired = $state(false)
  /** This browser just spent the operator token: offer it a passkey while
      the node still lets it enroll the first one without one. */
  justPaired = $state(false)
  lastSeq = 0

  private source: EventSource | null = null
  private wasConnected = false
  private reconnectTimer: ReturnType<typeof setTimeout> | undefined
  private lostTimer: ReturnType<typeof setTimeout> | undefined
  private resumeWatched = false
  private interventionTimer: ReturnType<typeof setInterval> | undefined

  /** The node that served this interface. */
  get node(): NodeInfo | null {
    return this.nodes.find((n) => n.is_self) ?? null
  }

  connect() {
    if (this.source) return
    void this.refetch()
    clearInterval(this.interventionTimer)
    this.interventionTimer = setInterval(() => void this.refreshInterventions(), INTERVENTION_POLL_MS)
    // A tapped notification reuses this window and says where to go.
    if (typeof navigator !== 'undefined' && 'serviceWorker' in navigator) {
      navigator.serviceWorker.addEventListener('message', (m) => {
        const d = (m as MessageEvent).data
        if (d && d.type === 'navigate' && typeof d.path === 'string') router.go(d.path)
      })
    }
    this.watchResume()
    this.openStream()
  }

  /** The strip's "Retry now": open the stream again at once instead of waiting out the browser's backoff. */
  retry() {
    if (this.authRequired) return
    if (!this.source) return this.connect()
    if (this.source.readyState === EventSource.OPEN) return
    this.source.close()
    this.source = null
    this.openStream()
  }

  /** Counts down to saying the connection is lost, unless the stream opens first. */
  private armLost() {
    if (this.lostTimer !== undefined) return
    this.lostTimer = setTimeout(() => {
      this.lostTimer = undefined
      if (!this.connected) this.connectionLost = true
    }, STREAM_LOST_GRACE_MS)
  }

  /** A phone suspends a backgrounded app and its stream with it; the browser's
      own retry then waits out a backoff. Coming back to the app, or back
      online, reconnects at once instead. */
  private watchResume() {
    if (this.resumeWatched || typeof document === 'undefined') return
    this.resumeWatched = true
    const resume = () => {
      if (document.visibilityState !== 'visible' || this.authRequired || !this.source) return
      if (this.source.readyState === EventSource.OPEN) return
      this.source.close()
      this.source = null
      this.openStream()
    }
    document.addEventListener('visibilitychange', resume)
    window.addEventListener('pageshow', resume)
    window.addEventListener('online', resume)
  }

  private openStream() {
    this.armLost()
    // EventSource resends Last-Event-ID on its own reconnects; the node replays
    // persisted events after it. A stream reopened on resume starts without
    // one, so it names the last event it saw in the query instead.
    const source = new EventSource(this.lastSeq > 0 ? `/api/stream?after=${this.lastSeq}` : '/api/stream')
    this.source = source
    source.onopen = () => {
      if (this.source !== source) return
      clearTimeout(this.lostTimer)
      this.lostTimer = undefined
      this.connectionLost = false
      this.connected = true
      if (this.wasConnected) {
        // Frames may have been missed while down: drop ephemeral state, which
        // the replayed events supersede.
        this.openChunks = new Map()
        this.toolProgress = new Map()
        this.toolOutput = new Map()
      }
      if (refetchOnOpen(this.wasConnected, this.refetching, Object.values(this.loads))) void this.refetch()
      this.wasConnected = true
    }
    source.onerror = () => {
      if (this.source !== source) return
      this.connected = false
      this.armLost()
      // EventSource reports no status, so a node that wants a login looks
      // exactly like a node that is down. Ask a request that can answer.
      void this.probeAuth()
    }
    for (const name of [
      'event',
      'chunk',
      'tool_update',
      'session',
      'queue',
      'reviews',
      'node',
      'mesh',
      'providers',
      'promotions',
      'changes',
      'name',
      'awake',
      'restart',
      'publication',
      'review_detail',
      'schedules',
      'pin_offers',
      'transfers',
    ] as const) {
      source.addEventListener(name, (m) => this.onFrame(JSON.parse((m as MessageEvent).data)))
    }
    // An external lane's log: read here only for how an allowed call ended.
    source.addEventListener('external_event', (m) => {
      const e = JSON.parse((m as MessageEvent).data) as ExternalEvent
      this.noteSettled(settledFrom(e.kind, e.ref_id, e.payload, e.at_ms))
    })
  }

  async refetch() {
    // Settled, not all-or-nothing: these are six independent snapshots, and
    // one of them failing used to discard the other five. `mesh` left null
    // that way reads on the Nodes screen as "no hub configured" — a claim the
    // SPA has not heard — and nothing refetches until the stream reconnects.
    this.refetching = true
    const results = await Promise.allSettled([
      api.nodes(),
      api.mesh(),
      api.channels(),
      api.queue(),
      api.sessions(),
      api.providers(),
    ]).finally(() => (this.refetching = false))
    // Operator names: a page shows generated names until these arrive, and
    // an older node has no such route.
    void api
      .names()
      .then((r) => setOperatorNames(r.names))
      .catch(() => {})
    // Nothing else depends on it, and an older node has no such route.
    void api
      .awake()
      .then((a) => (this.awake = a))
      .catch(() => {})
    void this.refreshRestart()
    const [nodes, mesh, channels, queue, sessions, providers] = results
    this.loads = {
      nodes: settledLoad(this.loads.nodes, nodes),
      mesh: settledLoad(this.loads.mesh, mesh),
      channels: settledLoad(this.loads.channels, channels),
      queue: settledLoad(this.loads.queue, queue),
      sessions: settledLoad(this.loads.sessions, sessions),
      providers: settledLoad(this.loads.providers, providers),
    }
    this.nodes = kept(nodes, [] as NodeInfo[]).reduce(upsertNode, [] as NodeInfo[])
    learnRuntimes(this.nodes)
    this.mesh = kept(mesh, this.mesh)
    this.channels = kept(channels, this.channels)
    this.providers = kept(providers, this.providers)
    this.queue = kept(queue, this.queue)
    this.sessions = kept(
      sessions,
      [...this.sessions.values()],
    ).reduce((m, s) => m.set(s.id, s), new Map<string, Session>())
    // Providers are allowed to fail on their own: a node that serves none
    // still has a usable interface.
    const load = results.filter((r) => r !== providers)
    if (wantsLogin(load)) {
      this.authRequired = true
      return
    }
    if (!allAnswered(load)) return
    if (this.openSession) await this.loadEvents(this.openSession).catch(() => {})
    await this.refreshInterventions()
    this.authRequired = false
    // The cookie may be new; the device follows it.
    void push.resync()
  }

  /**
   * Questions and issue drafts, which arrive by polling rather
   * than by frame.
   * Settled independently: an issue endpoint that fails must not blank the
   * questions, because a blanked list reads as "nothing waiting on you".
   */
  async refreshInterventions() {
    // Nothing to poll at a door that will not open; `refetch` resumes it.
    if (this.authRequired) return
    const [questions, issues, pins, records, transfers] = await Promise.allSettled([
      api.operatorQuestions(),
      api.operatorIssues(),
      api.pinOffers(),
      api.recordsWaiting(),
      api.waitingTransfers(),
    ])
    if (questions.status === 'fulfilled') this.ownQuestions = questions.value.questions
    if (issues.status === 'fulfilled') this.ownIssues = issues.value.issues
    if (pins.status === 'fulfilled') this.ownPins = pinCards(pins.value)
    if (records.status === 'fulfilled') this.records = records.value
    if (transfers.status === 'fulfilled') this.ownTransfers = transfers.value.transfers
    this.mergeInterventions()
    // Peers answer on their own time: one that is slow or asleep, behind a
    // mesh timeout, must not hold back this node's own lists, nor overlap
    // a read of itself still waiting.
    if (this.interventionPolls++ % PEER_POLL_EVERY === 0 && !this.readingPeers) {
      this.readingPeers = true
      void this.refreshPeerInterventions().finally(() => {
        this.readingPeers = false
        this.mergeInterventions()
      })
    }
    await this.refreshSchedules()
  }

  private mergeInterventions() {
    this.questions = withPeers(this.ownQuestions, this.peerQuestions)
    this.issues = withPeers(this.ownIssues, this.peerIssues)
    this.pins = withPeers(this.ownPins, this.peerPins)
    this.transfers = withPeers(this.ownTransfers, this.peerTransfers)
  }

  /** Each reachable peer's own questions and issue drafts (#1299). A peer
      that cannot be read keeps what it last showed while it stays
      reachable; one that is away shows nothing, since nothing of it could
      be acted on. */
  private async refreshPeerInterventions() {
    const peers = this.nodes.filter((node) => !node.is_self && node.reachable)
    const questions = new Map<string, OperatorQuestion[]>()
    const issues = new Map<string, OperatorIssue[]>()
    const pins = new Map<string, PinCard[]>()
    const transfers = new Map<string, TransferWaiting[]>()
    await Promise.all(
      peers.map(async (peer) => {
        const [q, i, p, t] = await Promise.allSettled([
          api.operatorQuestions(peer.id),
          api.operatorIssues(peer.id),
          api.pinOffers(peer.id),
          api.waitingTransfers(peer.id),
        ])
        const keptQ = this.peerQuestions.get(peer.id)
        const keptI = this.peerIssues.get(peer.id)
        const keptP = this.peerPins.get(peer.id)
        const keptT = this.peerTransfers.get(peer.id)
        if (q.status === 'fulfilled') questions.set(peer.id, q.value.questions)
        else if (keptQ) questions.set(peer.id, keptQ)
        if (i.status === 'fulfilled') issues.set(peer.id, i.value.issues)
        else if (keptI) issues.set(peer.id, keptI)
        if (p.status === 'fulfilled') pins.set(peer.id, pinCards(p.value))
        else if (keptP) pins.set(peer.id, keptP)
        if (t.status === 'fulfilled') transfers.set(peer.id, t.value.transfers)
        else if (keptT) transfers.set(peer.id, keptT)
      }),
    )
    this.peerQuestions = questions
    this.peerIssues = issues
    this.peerPins = pins
    this.peerTransfers = transfers
  }

  /** Schedules, read again when the node says they changed and with the interventions. */
  async refreshSchedules() {
    if (this.authRequired) return
    try {
      this.schedules = (await api.schedules()).schedules
    } catch {
      /* an older node has none; a failure keeps what was shown */
    }
  }

  /** Distinguish "log in" from "unreachable" after the stream drops. */
  private async probeAuth() {
    try {
      await api.node()
      this.authRequired = false
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) {
        this.authRequired = true
        // Stop reconnecting at a door that will not open until the operator
        // logs in; `signIn` reconnects.
        this.source?.close()
        this.source = null
      }
    }
  }

  /** Exchange the operator token for a cookie, then start over. */
  async signIn(token: string) {
    await api.login(token)
    this.justPaired = true
    this.signedIn()
  }

  /** The cookie is here (from the token, or a device approval another
      browser granted): start over. A device approval is not a pairing, so
      it offers no passkey. */
  signedIn() {
    this.authRequired = false
    this.source?.close()
    this.source = null
    this.wasConnected = false
    this.connect()
  }

  async signOut() {
    // The node forgets this session's devices anyway; unsubscribing too
    // keeps the browser from holding a subscription nothing will use.
    await push.disable().catch(() => {})
    await api.logout()
    clearInterval(this.interventionTimer)
    this.interventionTimer = undefined
    this.source?.close()
    this.source = null
    this.questions = []
    this.issues = []
    this.ownQuestions = []
    this.ownIssues = []
    this.peerQuestions = new Map()
    this.peerIssues = new Map()
    this.pins = []
    this.ownPins = []
    this.peerPins = new Map()
    this.records = null
    this.transfers = []
    this.ownTransfers = []
    this.peerTransfers = new Map()
    this.schedules = []
    this.authRequired = true
  }

  async open(sessionId: string) {
    this.openSession = sessionId
    this.events = []
    this.openChunks = new Map()
    this.toolProgress = new Map()
    this.toolOutput = new Map()
    await this.loadEvents(sessionId)
  }

  close() {
    this.openSession = null
    this.events = []
  }

  private async loadEvents(sessionId: string) {
    const events = await api.events(sessionId)
    if (this.openSession !== sessionId) return
    this.events = events
    for (const e of events) this.lastSeq = Math.max(this.lastSeq, e.seq)
  }

  private onFrame(frame: Frame) {
    switch (frame.type) {
      case 'event': {
        this.lastSeq = Math.max(this.lastSeq, frame.seq)
        this.noteSettled(settledFrom(frame.kind, frame.ref_id, frame.payload, frame.at_ms, frame.session_id))
        if (frame.session_id === this.openSession) {
          if (!this.events.some((e) => e.seq === frame.seq)) {
            // Mirrored history can arrive out of order (a backfill lands after
            // live events); keep the log sorted by the owner's clock.
            this.events = [...this.events, frame]
              .sort((a, b) => a.at_ms - b.at_ms || a.seq - b.seq)
              .slice(-MAX_LIVE_EVENTS)
          }
          // The persisted event supersedes the live buffer for its message.
          if (frame.kind === 'message' || frame.kind === 'thought') {
            const next = new Map(this.openChunks)
            next.delete(frame.ref_id ?? '')
            next.delete('')
            this.openChunks = next
          }
        }
        break
      }
      case 'chunk': {
        if (frame.session_id !== this.openSession) break
        const key = frame.message_id ?? ''
        const next = new Map(this.openChunks)
        const open = next.get(key)
        next.set(key, { kind: frame.kind, text: (open?.text ?? '') + frame.text })
        this.openChunks = next
        break
      }
      case 'tool_update': {
        if (frame.session_id !== this.openSession) break
        const next = new Map(this.toolProgress)
        next.set(frame.tool_call_id, frame.status ?? '')
        this.toolProgress = next
        if (typeof frame.output === 'string') {
          const out = new Map(this.toolOutput)
          out.set(frame.tool_call_id, frame.output)
          this.toolOutput = out
        }
        break
      }
      case 'session': {
        const next = new Map(this.sessions)
        next.set(frame.id, frame)
        this.sessions = next
        this.syncQueueSession(frame)
        break
      }
      case 'queue': {
        this.queue = { ...this.queue, waiting: frame.waiting }
        break
      }
      case 'reviews': {
        this.queue = { ...this.queue, reviews: frame.waiting }
        break
      }
      case 'node': {
        // A refreshed node (new model list, a refused state, a peer arriving or
        // dimming) reaches a live client without a reload. The frame carries a
        // `type` field the NodeInfo shape ignores.
        this.nodes = upsertNode(this.nodes, frame)
        learnRuntimes(this.nodes)
        break
      }
      case 'mesh': {
        const wasDown = this.mesh?.hub.state === 'unreachable'
        this.mesh = frame
        if (wasDown && frame.hub.state === 'connected') this.showReconnected(frame.queued)
        break
      }
      case 'providers': {
        this.providers = frame.providers
        break
      }
      case 'promotions': {
        this.queue = { ...this.queue, promotions: frame.waiting }
        break
      }
      case 'awake': {
        this.awake = frame
        break
      }
      case 'restart': {
        this.restart = frame
        break
      }
      case 'schedules': {
        void this.refreshSchedules()
        break
      }
      case 'pin_offers': {
        void api
          .pinOffers()
          .then((d) => {
            this.ownPins = pinCards(d)
            this.mergeInterventions()
          })
          .catch(() => {})
        break
      }
      case 'transfers': {
        void api
          .waitingTransfers()
          .then((d) => {
            this.ownTransfers = d.transfers
            this.mergeInterventions()
          })
          .catch(() => {})
        break
      }
      case 'review_detail': {
        const next = new Map(this.reviewPushes)
        next.set(frame.review_id, Date.now())
        this.reviewPushes = next
        break
      }
      case 'publication': {
        const { type: _, ...progress } = frame
        const next = new Map(this.publications)
        next.set(progress.review_id, progress)
        this.publications = next
        break
      }
      case 'name': {
        applyOperatorName(frame.kind, frame.id, frame.name)
        break
      }
      case 'changes': {
        if (frame.changes.some((c) => c.table === 'document')) this.docsVersion += 1
        if (frame.changes.some((c) => c.table === 'work_item')) this.workVersion += 1
        break
      }
    }
  }

  /** Read the restart status again: after a save, the node's own frame
      can be up to one look behind. An older node has no such route. */
  async refreshRestart() {
    try {
      this.restart = await api.restartStatus()
    } catch {
      // Keep what was shown.
    }
  }

  /** An allowed call ended: kept for whoever is waiting on it. */
  private noteSettled(outcome: AllowedOutcome | null) {
    if (!outcome) return
    this.settled = [outcome, ...this.settled.filter((o) => o.id !== outcome.id)].slice(0, MAX_SETTLED)
  }

  /** The operator opened a call that did not run: the feed lets it go. */
  markOutcomeSeen(id: string) {
    if (this.seenOutcomes.has(id)) return
    const next = new Set(this.seenOutcomes)
    next.add(id)
    this.seenOutcomes = next
    saveSeen(next)
  }

  private showReconnected(delivered: number) {
    this.reconnected = delivered
    clearTimeout(this.reconnectTimer)
    this.reconnectTimer = setTimeout(() => (this.reconnected = null), RECONNECTED_BANNER_MS)
  }

  private syncQueueSession(s: Session) {
    this.queue = applySessionFrame(this.queue, s)
  }

  waitingFor(sessionId: string): Permission[] {
    return this.queue.waiting.filter((p) => p.session_id === sessionId)
  }

  /** Forget what this tab heard of a review's publication, before a new attempt at it. */
  forgetPublication(reviewId: string) {
    if (!this.publications.has(reviewId)) return
    const next = new Map(this.publications)
    next.delete(reviewId)
    this.publications = next
  }

  reviewsFor(sessionId: string): Review[] {
    return this.queue.reviews.filter((r) => r.session_id === sessionId)
  }
}

export const store = new Store()
