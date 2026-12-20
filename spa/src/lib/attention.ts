// What "waiting on you" is allowed to mean.
//
// The count used to be the length of everything parked in the operator's bay:
// requests, reviews, promotions, issue drafts. Most of it was not a decision.
// A review the agent is revising, a publication already in flight, a request
// on a node the hub cannot reach — none of those move because a person looks
// at them, and a badge that counts them teaches its reader to ignore it.
//
// So every waiting thread is sorted into one of three lanes and only the first
// is counted. Nothing is dropped: the other two keep their durable threads,
// each carrying the reason it is not yours, so a thread is never lost to make
// a number look better.

import { nodeLabel, unreachableReason } from './nodes'
import { isApproval, withheldOptions } from './permission'
import type {
  MeshState,
  NodeInfo,
  OperatorIssue,
  OperatorQuestion,
  Permission,
  Promotion,
  Review,
  PinCard,
  RecordsWaiting,
  RepoWaiting,
  Schedule,
  WaitingChannelSetting,
  TransferWaiting,
  Session,
} from './types'

export type Lane =
  /** A person can decide this now, and nothing else will. */
  | 'decision'
  /** The agent holds it: revising after changes were asked for, or carrying
   *  on after a request lapsed into its default denial. */
  | 'agent'
  /** Something outside this node holds it: a publication in flight, an
   *  outcome to reconcile, a node that has to come back first. */
  | 'external'

interface Base {
  /** Stable across frames, so a list keyed by it does not re-mount. */
  key: string
  lane: Lane
  /** Why it is not yours to decide. Null on the decision lane. */
  reason: string | null
  created_ms: number
}

export type Thread =
  | (Base & { kind: 'question'; question: OperatorQuestion })
  | (Base & { kind: 'permission'; permission: Permission })
  | (Base & { kind: 'review'; review: Review })
  | (Base & { kind: 'issue'; issue: OperatorIssue })
  | (Base & { kind: 'promotion'; promotion: Promotion })
  | (Base & { kind: 'schedule'; schedule: Schedule })
  | (Base & { kind: 'pin'; pin: PinCard & { held_by?: string } })
  | (Base & { kind: 'record'; repo: RepoWaiting; setting?: undefined })
  | (Base & { kind: 'record'; setting: WaitingChannelSetting; repo?: undefined })
  | (Base & { kind: 'transfer'; transfer: TransferWaiting & { held_by?: string } })
  | (Base & { kind: 'paused'; session: Session })

export interface Attention {
  /** The number the badge and the heading show: actionable human decisions. */
  count: number
  decisions: Thread[]
  agent: Thread[]
  external: Thread[]
}

export interface AttentionInput {
  questions?: OperatorQuestion[]
  permissions?: Permission[]
  reviews?: Review[]
  issues?: OperatorIssue[]
  promotions?: Promotion[]
  /** Paused schedules wait on the operator to resume them. */
  schedules?: Schedule[]
  /** Operator keys offered a node that pins none, each on that node (`held_by` for a peer). */
  pins?: (PinCard & { held_by?: string })[]
  /** Channel records waiting for the operator key's holder: listed only on such a node. */
  records?: RecordsWaiting | null
  /** Staged session packages waiting to be imported, each on the node that holds it. */
  transfers?: (TransferWaiting & { held_by?: string })[]
  /** Sessions; those the node paused for the operator (`paused_for`) are decisions. */
  sessions?: Session[]
  nodes?: NodeInfo[]
  mesh?: MeshState | null
  now?: number
}

/** Requests expire, so they are answered before reviews; the node already
 *  orders each list oldest first and this preserves that within a kind. */
const RANK: Record<Thread['kind'], number> = {
  question: 0,
  permission: 1,
  review: 2,
  issue: 3,
  paused: 4,
  promotion: 5,
  pin: 6,
  record: 7,
  transfer: 8,
  schedule: 9,
}

export interface Verdict {
  lane: Lane
  reason: string | null
}

const YOURS: Verdict = { lane: 'decision', reason: null }

/**
 * A permission request. `held` is the reason its owning node cannot be
 * reached, or null. `confirmedOn` names the peer that holds it when allowing
 * it is an admin action that peer confirms with its own passkey: it can be
 * turned down here, but not allowed, so it is not counted as yours.
 *
 * Expiry is a denial, not a deferral: once a request lapses the node rejects
 * it once on the operator's behalf, so it stops being a decision at the
 * deadline rather than when the sweep gets to it.
 */
export function permissionVerdict(
  p: Permission,
  held: string | null,
  now: number,
  confirmedOn: string | null = null,
): Verdict {
  if (held !== null) return { lane: 'external', reason: held }
  if (confirmedOn !== null && p.expires_ms > now) {
    return { lane: 'external', reason: `allow on ${confirmedOn} · that needs its passkey; rejecting it works here` }
  }
  const approval = isApproval(p)
  if (p.expires_ms <= now) {
    return {
      lane: 'agent',
      reason: approval ? 'expired unanswered · nothing ran' : 'expired unanswered · denied by default',
    }
  }
  // An approval is run by the node, so the session that asked having ended
  // leaves it as much yours to decide as before.
  if (approval) return YOURS
  const state = p.intent?.session_state
  if (state === 'closed' || state === 'killed_budget' || state === 'failed') {
    return { lane: 'agent', reason: 'session ended · denied by default, nothing left to allow' }
  }
  return YOURS
}

/** A review or narrative report. `held` as above. */
export function reviewVerdict(r: Review, held: string | null): Verdict {
  if (held !== null) return { lane: 'external', reason: held }
  if (r.state === 'revising') return { lane: 'agent', reason: 'changes requested · the agent is revising' }
  if (r.state === 'publishing') {
    return { lane: 'external', reason: 'publication in flight · reconcile the outcome before retrying' }
  }
  // `claimed` is this operator reading it. It is still theirs to decide.
  return YOURS
}

/** An issue draft. Returns null when it is done and belongs in no lane. */
export function issueVerdict(i: OperatorIssue): Verdict | null {
  if (i.state === 'published' || i.state === 'discarded') return null
  if (i.state === 'publishing') return { lane: 'external', reason: 'publication in flight' }
  if (i.state === 'uncertain') {
    return { lane: 'external', reason: 'publication outcome uncertain · reconcile before retrying' }
  }
  return YOURS
}

/** Every waiting thread, sorted into its lane. */
export function attention(input: AttentionInput): Attention {
  const now = input.now ?? Date.now()
  const nodes = input.nodes ?? []
  const mesh = input.mesh ?? null
  const held = (nodeId: string) => unreachableReason(nodes, mesh, nodeId)
  const threads: Thread[] = []

  for (const question of input.questions ?? []) {
    if (question.state !== 'unanswered') continue
    threads.push({
      key: `question:${question.id}`,
      kind: 'question',
      question,
      created_ms: question.created_ms,
      ...YOURS,
    })
  }
  // A peer's card whose allow that peer confirms with its own passkey.
  const confirmedOn = (p: Permission) =>
    withheldOptions(nodes, p).includes('allow_once') ? nodeLabel(nodes, p.node_id) : null
  for (const permission of input.permissions ?? []) {
    threads.push({
      key: `permission:${permission.id}`,
      kind: 'permission',
      permission,
      created_ms: permission.created_ms,
      ...permissionVerdict(permission, held(permission.node_id), now, confirmedOn(permission)),
    })
  }
  for (const review of input.reviews ?? []) {
    threads.push({
      key: `review:${review.id}`,
      kind: 'review',
      review,
      created_ms: review.created_ms,
      ...reviewVerdict(review, held(review.node_id)),
    })
  }
  for (const issue of input.issues ?? []) {
    const verdict = issueVerdict(issue)
    if (!verdict) continue
    threads.push({
      key: `issue:${issue.id}`,
      kind: 'issue',
      issue,
      created_ms: issue.created_ms,
      ...verdict,
    })
  }
  for (const promotion of input.promotions ?? []) {
    if (promotion.state !== 'open') continue
    threads.push({
      key: `promotion:${promotion.id}`,
      kind: 'promotion',
      promotion,
      created_ms: promotion.created_ms,
      ...YOURS,
    })
  }

  // A paused schedule fires again only once it is resumed, and only the
  // operator resumes it. One on a node out of reach waits for that node.
  for (const schedule of input.schedules ?? []) {
    if (!schedule.paused) continue
    threads.push({
      key: `schedule:${schedule.id}`,
      kind: 'schedule',
      schedule,
      created_ms: schedule.paused.at_ms,
      ...(schedule.unreachable ? { lane: 'external' as const, reason: schedule.unreachable } : YOURS),
    })
  }

  // A pin is accepted only on the member, with its own passkey: offered to
  // a peer, it can be rejected here but not allowed, so it is not yours here.
  for (const pin of input.pins ?? []) {
    const off = pin.held_by ? held(pin.held_by) : null
    const verdict: Verdict =
      off !== null
        ? { lane: 'external', reason: off }
        : pin.held_by
          ? { lane: 'external', reason: `accept on ${nodeLabel(nodes, pin.held_by)} with its own passkey; rejecting it works here` }
          : YOURS
    threads.push({ key: `pin:${pin.id}`, kind: 'pin', pin, created_ms: pin.offered_ms, ...verdict })
  }

  // A channel's record other nodes changed or disagree on: until the
  // operator chooses, the node that changed it keeps the channel's current
  // one, so the change silently does nothing.
  const latest = (proposals: { received_ms: number }[]) => Math.max(0, ...proposals.map((p) => p.received_ms))
  if (input.records?.holds_operator_key) {
    for (const repo of input.records.repos) {
      threads.push({ key: `record:repo:${repo.repo}`, kind: 'record', repo, created_ms: latest(repo.proposals), ...YOURS })
    }
    for (const setting of input.records.settings) {
      threads.push({
        key: `record:setting:${setting.channel}:${setting.key}`,
        kind: 'record',
        setting,
        created_ms: latest(setting.proposals),
        ...YOURS,
      })
    }
  }

  // A session moved, handed off or forked here waits until someone imports
  // it; a move's source keeps running until then.
  for (const transfer of input.transfers ?? []) {
    const off = transfer.held_by ? held(transfer.held_by) : null
    threads.push({
      key: `transfer:${transfer.id}`,
      kind: 'transfer',
      transfer,
      created_ms: transfer.created_ms,
      ...(off !== null ? { lane: 'external' as const, reason: off } : YOURS),
    })
  }

  // A session the node paused for the operator: a sign-in, a raised budget,
  // or a look after the watchdog carries it on, and nothing else will. One
  // the operator paused, or one waiting out its provider's reset, has no
  // `paused_for`.
  for (const session of input.sessions ?? []) {
    if (session.state !== 'paused' || !session.paused_for) continue
    const off = held(session.node_id)
    threads.push({
      key: `paused:${session.id}`,
      kind: 'paused',
      session,
      created_ms: session.paused_for.at_ms,
      ...(off !== null ? { lane: 'external' as const, reason: off } : YOURS),
    })
  }

  threads.sort((a, b) => RANK[a.kind] - RANK[b.kind] || a.created_ms - b.created_ms)
  const lane = (l: Lane) => threads.filter((t) => t.lane === l)
  const decisions = lane('decision')
  return { count: decisions.length, decisions, agent: lane('agent'), external: lane('external') }
}

/** What a permission card says the session was started to do. */
export function intentLabel(p: Permission): string {
  const intent = p.intent
  if (!intent) return 'intent unavailable'
  const parts = [
    intent.work_item_title ?? 'no task',
    intent.phase,
    intent.channel,
    intent.branch,
  ].filter((part): part is string => Boolean(part))
  return parts.join(' · ')
}
