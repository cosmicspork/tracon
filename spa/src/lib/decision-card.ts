// One model for every card that waits on the operator: a permission or a
// held call (approval, egress ask), an issue draft, and an operator question.
// `DecisionCard.svelte` draws it as Home's queue row, with its answers in
// three fixed places on the right (open, no, yes: @tracon/ui's `.slots`) so
// the yes answer sits at the same x down a lane, and any other answer on a
// line under them. Full text (a draft's body, a held call's arguments) is
// read on the item's own page, never on the card.
import { api } from './api'
import { intentLabel } from './attention'
import { formatExpiry } from './format'
import { ICON } from './icons'
import { draftHref, draftSummary, ISSUE_REPO } from './issue-draft'
import { cannotReach, HELD_TITLE, nodeById, nodeLabel, STALE_TITLE, staleReason, unreachableReason } from './nodes'
import {
  argumentsHash,
  cardRequest,
  isApproval,
  isEgress,
  isWarmUpEgress,
  peerAdminCard,
  peerPreviewFirst,
  policyNote,
  policyNoteLine,
  withheldOptions,
} from './permission'
import { permissionOptions, type MeshState, type NodeInfo, type OperatorIssue, type OperatorQuestion, type Permission } from './types'

/** What a card is read against: the node list, the mesh, the time, and this node's id. */
export interface CardContext {
  nodes: NodeInfo[]
  mesh: MeshState | null
  now: number
  self?: string | null
}

/** An answer: a button (`id`), a link (`href`), or a line of text (neither). */
export interface CardAction {
  id?: string
  href?: string
  label: string
  /** `lnk`, `lnk d` (turning it down), `btn p` (the yes answer), or `why` for text. */
  style: 'lnk' | 'lnk d' | 'btn p' | 'why'
  title?: string
  /** Shown but not given: clicking does nothing, and `reason` says why. */
  disabled?: boolean
  reason?: string
  testid?: string
  external?: boolean
}

/** A fact under the title: text, a link, or the node it is on. */
export interface MetaPart {
  text: string
  href?: string
  icon?: string
  /** An identifier (a command, a path): set in <code>, in mono. */
  code?: boolean
}

/** A line under the facts: possibly decided elsewhere, a failure, or a policy note. */
export interface CardNote {
  kind: 'stale' | 'err' | 'policy'
  text: string
  title?: string
  href?: string
  link?: string
}

export interface QuestionReply {
  prompt: string
  choices: string[]
  /** Why answering, or withdrawing, cannot be done from here, or null. */
  answerHeld: string | null
  cancelHeld: string | null
}

export type CardSource =
  | { kind: 'permission'; permission: Permission }
  | { kind: 'issue'; issue: OperatorIssue }
  | { kind: 'question'; question: OperatorQuestion; askedOn: string }

export interface DecisionModel {
  key: string
  label: string
  icon: string
  tone: 'wait' | 'dim'
  created_ms: number
  title: string
  titleHref: string | null
  meta: MetaPart[]
  /** What the session was started to do, and the ways into it. */
  intent: { text: string; branch: string | null; session_id: string | null; task_id: string | null } | null
  /** The item's own page. */
  href: string | null
  slots: { open: CardAction | null; no: CardAction | null; yes: CardAction | null }
  extras: CardAction[]
  /** Why there is nothing to answer: its node is out of reach, or it lapsed. */
  why: { text: string; title?: string } | null
  notes: CardNote[]
  /** A harness permission's whole request, shown folded. */
  request: string | null
  reply: QuestionReply | null
  source: CardSource
}

// The extra answers a card can give, in the order they are offered, with
// what each does.
const EXTRA_KINDS = ['allow_repo', 'allow_channel', 'allow_session', 'allow_restart'] as const

function rawTool(p: Pick<Permission, 'raw_input' | 'title'>): string {
  try {
    return String(JSON.parse(p.raw_input ?? 'null')?.tool ?? p.title)
  } catch {
    return p.title
  }
}

function rawCommand(p: Pick<Permission, 'raw_input'>): string | null {
  try {
    const input = JSON.parse(p.raw_input ?? 'null')
    return typeof input?.command === 'string' ? input.command : null
  } catch {
    return null
  }
}

/** What the session was started to do, its branch apart so it is set as an identifier. */
function intentLine(p: Permission): DecisionModel['intent'] {
  const branch = p.intent?.branch ?? null
  const text = intentLabel(p.intent && branch ? { ...p, intent: { ...p.intent, branch: null } } : p)
  return { text, branch, session_id: p.session_id ?? null, task_id: p.intent?.work_item_id ?? null }
}

export function permissionCard(p: Permission, ctx: CardContext): DecisionModel {
  const owner = nodeById(ctx.nodes, p.node_id)
  const peer = !owner?.is_self
  const where = nodeLabel(ctx.nodes, p.node_id)
  const withheld = withheldOptions(ctx.nodes, p)
  const adminOnPeer = peerAdminCard(ctx.nodes, p)
  // A peer's held plugin call is allowed on its page, once the preview is read.
  const previewFirst = peerPreviewFirst(ctx.nodes, p)
  const options = permissionOptions(p).filter((o) => !withheld.includes(o.option_id))
  // Allowing it is the owner's to confirm; turning it down is still yours.
  const allowElsewhere = withheld.includes('allow_once')
  const egress = isEgress(p)
  const warmUp = isWarmUpEgress(p)
  const held = unreachableReason(ctx.nodes, ctx.mesh, p.node_id)
  const stale = held === null ? staleReason(ctx.nodes, p.node_id) : null
  // An unanswered request is denied when it expires: once it has lapsed there
  // is no decision left to offer, and a live button would record a deferral
  // as consent.
  const lapsed = p.expires_ms <= ctx.now
  const approval = isApproval(p)
  const restartable = options.some((o) => o.kind === 'allow_restart')
  const note = policyNote(p)
  const command = rawCommand(p)
  // A harness's own "always" is never offered: the node's session grant is,
  // named for exactly how wide it is. A fetch card's answers say what each does.
  const named = egress || options.some((o) => o.kind === 'allow_channel')
  const label = (kind: string, name: string) => (named ? name : ({ allow_once: 'Allow', reject_once: 'Deny' } as Record<string, string>)[kind] ?? name)

  const meta: MetaPart[] = [{ text: where, icon: ICON.runner, code: true }, { text: p.kind ?? 'tool' }]
  meta.push({ text: lapsed ? (approval ? 'expired · nothing ran' : 'expired · denied by default') : formatExpiry(p.expires_ms, ctx.now) })
  if (!lapsed) {
    const why = warmUp
      ? 'the warm-up was refused; saving the host warms it again'
      : egress
        ? 'the session was refused and retries once you answer'
        : restartable
          ? 'Allow leaves the session in its old sandbox; restarting carries it on in the new setup'
          : approval
            ? 'nothing is waiting; allowing it runs the call'
            : null
    if (why) meta.push({ text: why })
  }
  if (command && command !== p.title) meta.push({ text: command, code: true })

  const notes: CardNote[] = []
  if (stale) notes.push({ kind: 'stale', text: stale, title: STALE_TITLE })
  if (note) {
    notes.push(
      note.signs_here
        ? { kind: 'policy', text: policyNoteLine(note, rawTool(p)), href: '/settings#everywhere', link: 'apply it in Settings › Policy' }
        : { kind: 'policy', text: `${policyNoteLine(note, rawTool(p))} · ${note.key_holders.length ? `sign it on ${note.key_holders.join(' or ')}` : 'sign it where the operator key is'}` },
    )
  }

  const open: CardAction | null =
    approval && owner
      ? {
          href: `/approvals/${p.id}`,
          label: 'Open',
          style: 'lnk',
          title: peer ? `Read it, with its preview, from ${where}, and decide it` : 'Read, edit, and decide it on its own page',
        }
      : null
  let no: CardAction | null = null
  let yes: CardAction | null = null
  const extras: CardAction[] = []
  let why: DecisionModel['why'] = null
  if (held !== null) {
    why = { text: held, title: HELD_TITLE }
  } else if (lapsed) {
    why = { text: approval ? 'expired unanswered · nothing ran' : 'denied by default' }
  } else {
    const reject = options.find((o) => o.kind === 'reject_once')
    if (reject) no = { id: reject.option_id, label: label(reject.kind, reject.name), style: 'lnk d' }
    const allow = options.find((o) => o.kind === 'allow_once')
    // The yes slot always reads Allow, so it is the same word at the same x
    // down a lane; an answer named more exactly ("Allow once") says so in its title.
    const fullName = allow && allow.name && allow.name !== 'Allow' ? allow.name : undefined
    if (allow) {
      yes = previewFirst
        ? {
            id: allow.option_id,
            label: 'Allow',
            style: 'btn p',
            disabled: true,
            reason: `Allow on its page: ${where} takes it only after its plugin's preview has been read there`,
            testid: 'preview-first',
          }
        : {
            id: allow.option_id,
            label: 'Allow',
            style: 'btn p',
            title: restartable ? 'Writes the entry; the running session keeps its old sandbox' : fullName,
          }
    }
    for (const kind of EXTRA_KINDS) {
      for (const o of options.filter((x) => x.kind === kind)) {
        const title =
          kind === 'allow_repo'
            ? warmUp
              ? "Adds it to the repository's egress and warms the cache again"
              : "Also adds it to the repository's egress for later sessions"
            : kind === 'allow_channel'
              ? "Adds the pattern to this channel's fetch allow list, then fetches; a signed denial still wins"
              : kind === 'allow_session'
                ? egress
                  ? 'Opens the host until this session ends'
                  : 'Recorded on the session; a signed denial still wins'
                : 'Writes the entry, rebuilds the repository\'s image and preparation, then carries the session on in the new setup, uncommitted files kept'
        extras.push({ id: o.option_id, label: kind === 'allow_channel' || kind === 'allow_restart' ? o.name : label(o.kind, o.name), style: 'lnk', title })
      }
    }
    if (adminOnPeer) {
      extras.push({
        label: `admin action on ${where}`,
        style: 'why',
        testid: 'admin-on-peer',
        title: `Allowing it asks for your passkey. ${where} takes it only with the operator's word, signed by the operator key here or at the mesh's home.`,
      })
    }
    if (allowElsewhere) extras.push({ label: `allow on ${where}`, style: 'why', testid: 'decide-on-owner', title: "Confirmed with that node's passkey" })
  }

  return {
    key: `permission:${p.id}`,
    label: egress ? 'Egress' : approval ? 'Approval' : 'Permission',
    icon: egress ? ICON.fetch : ICON.ask,
    tone: held !== null || lapsed || stale !== null ? 'dim' : 'wait',
    created_ms: p.created_ms,
    title: p.title,
    titleHref: null,
    meta,
    intent: intentLine(p),
    href: open?.href ?? null,
    slots: { open, no, yes },
    extras,
    why,
    notes,
    request: cardRequest(p),
    reply: null,
    source: { kind: 'permission', permission: p },
  }
}

export function issueCard(i: OperatorIssue, ctx: CardContext): DecisionModel {
  // A peer's draft is decided on that peer, so only while it can be reached.
  const held = cannotReach(ctx.nodes, ctx.mesh, i.held_by)
  const waiting = i.state === 'draft' || i.state === 'uncertain'
  const stale = held === null ? staleReason(ctx.nodes, i.held_by) : null
  const href = draftHref(i)
  // The repository it publishes to is an identifier; the counts are words.
  const meta: MetaPart[] = draftSummary(i).map((text) => (text === `→ ${ISSUE_REPO}` ? { text: ISSUE_REPO, icon: '→', code: true } : { text }))
  if (i.state !== 'draft') meta.push({ text: i.state === 'uncertain' ? 'publication uncertain · open it to reconcile' : i.state })
  if (i.held_by) meta.push({ text: nodeLabel(ctx.nodes, i.held_by), icon: ICON.runner, code: true })
  if (i.session_id) meta.push({ text: 'session', href: `/sessions/${i.session_id}` })
  const notes: CardNote[] = []
  if (stale) notes.push({ kind: 'stale', text: stale, title: STALE_TITLE })
  if (i.publish_error) notes.push({ kind: 'err', text: `Last publication failed: ${i.publish_error}` })

  let no: CardAction | null = null
  let yes: CardAction | null = null
  const extras: CardAction[] = []
  let why: DecisionModel['why'] = null
  if (held !== null) {
    why = { text: held, title: HELD_TITLE }
  } else if (i.state === 'draft') {
    no = { id: 'discard', label: 'Discard', style: 'lnk d', title: 'Discard without a reason; open it to give the agent one' }
    yes = { id: 'publish', label: 'Publish', style: 'btn p' }
  } else if (i.published_url) {
    extras.push({ href: i.published_url, label: `#${i.published_number ?? 'issue'}`, style: 'lnk', external: true })
  }
  return {
    key: `issue:${i.id}`,
    label: 'Issue draft',
    icon: ICON.forge,
    tone: held !== null || !waiting || stale !== null ? 'dim' : 'wait',
    created_ms: i.created_ms,
    title: i.title,
    titleHref: href,
    meta,
    intent: null,
    href,
    slots: {
      open: { href, label: 'Open', style: 'lnk', title: 'Read the body, its attachments and the exact text publication sends' },
      no,
      yes,
    },
    extras,
    why,
    notes,
    request: null,
    reply: null,
    source: { kind: 'issue', issue: i },
  }
}

export function questionCard(q: OperatorQuestion, ctx: CardContext): DecisionModel {
  let choices: string[] = []
  try {
    const parsed = JSON.parse(q.choices_json)
    if (Array.isArray(parsed)) choices = parsed.map(String)
  } catch {
    /* no choices: a free-text answer */
  }
  // A question mirrored here is answered here, and the node that asked it
  // releases its session. One read from a peer's own list (`held_by`) is
  // answered on that peer, and any question is withdrawn where it was asked;
  // both with the operator's word when that is a peer (#1299).
  const own = q.node_id === ctx.self
  const askedOn = own ? '' : q.node_id
  const answerHeld = cannotReach(ctx.nodes, ctx.mesh, q.held_by)
  const cancelHeld = cannotReach(ctx.nodes, ctx.mesh, askedOn)
  const stale = answerHeld === null ? staleReason(ctx.nodes, q.held_by ?? askedOn) : null
  const meta: MetaPart[] = []
  if (!own) meta.push({ text: `on ${nodeLabel(ctx.nodes, q.node_id)}`, icon: ICON.runner })
  if (q.session_id) meta.push({ text: 'session', href: `/sessions/${q.session_id}` })
  const held = answerHeld ?? cancelHeld
  return {
    key: `question:${q.id}`,
    label: 'Operator question',
    icon: ICON.report_message,
    tone: answerHeld !== null ? 'dim' : 'wait',
    created_ms: q.created_ms,
    title: '',
    titleHref: null,
    meta,
    intent: null,
    href: null,
    slots: { open: null, no: null, yes: null },
    extras: [],
    why: held ? { text: held, title: HELD_TITLE } : null,
    notes: stale ? [{ kind: 'stale', text: stale, title: STALE_TITLE }] : [],
    request: null,
    reply: { prompt: q.prompt, choices, answerHeld, cancelHeld },
    source: { kind: 'question', question: q, askedOn },
  }
}

/** Whether a card has anything for the answer slots. */
export function hasSlots(m: Pick<DecisionModel, 'slots'>): boolean {
  return !!(m.slots.open || m.slots.no || m.slots.yes)
}

/**
 * Give an answer, as each card gave it before: a permission through
 * `api.answer` with the hash of the arguments it showed, an issue draft's
 * publish or discard on the node that holds it, and a question's answer
 * (`answer`, with a choice and or a note) or withdrawal (`cancel`).
 */
export async function runAction(source: CardSource, id: string, extra: { choice?: string; text?: string } = {}): Promise<void> {
  switch (source.kind) {
    case 'permission':
      await api.answer(source.permission.id, id, undefined, { argumentsHash: argumentsHash(source.permission) })
      return
    case 'issue': {
      const node = source.issue.held_by ?? ''
      if (id === 'publish') await api.publishOperatorIssue(source.issue.id, node)
      else if (id === 'discard') await api.discardOperatorIssue(source.issue.id, '', node)
      return
    }
    case 'question':
      if (id === 'cancel') await api.cancelOperatorQuestion(source.question.id, source.askedOn)
      else await api.answerOperatorQuestion(source.question.id, { choice: extra.choice, text: extra.text || undefined }, source.question.held_by ?? '')
      return
  }
}
