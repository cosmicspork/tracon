import { nodeById } from './nodes'
import type { NodeInfo, Permission } from './types'

/**
 * A brokered call held for the operator. Nothing waits on it: allowing it
 * makes the node run the call, so it outlives the session that asked and an
 * ended session does not make it moot.
 */
export function isApproval(p: Pick<Permission, 'raw_input'>): boolean {
  if (!p.raw_input) return false
  try {
    return typeof JSON.parse(p.raw_input)?.approval_id === 'string'
  } catch {
    return false
  }
}

/**
 * The hash of the arguments an approval card shows, which an answer sends
 * back so the node decides only the call that was read.
 */
export function argumentsHash(p: Pick<Permission, 'raw_input'>): string | undefined {
  if (!p.raw_input) return undefined
  try {
    const hash = JSON.parse(p.raw_input)?.arguments_hash
    return typeof hash === 'string' ? hash : undefined
  } catch {
    return undefined
  }
}

function rawTool(p: Pick<Permission, 'raw_input'>): unknown {
  if (!p.raw_input) return undefined
  try {
    return JSON.parse(p.raw_input)?.tool
  } catch {
    return undefined
  }
}

/**
 * An ask to reach a host: a session's, or a repository's warm-up's. Allowing
 * it opens the host to the session's own grant, or saves it to the
 * repository's egress; it runs nothing, and its arguments are not the
 * operator's to edit.
 */
export function isEgress(p: Pick<Permission, 'raw_input'>): boolean {
  const tool = rawTool(p)
  return tool === 'request_egress' || tool === 'prepare_egress'
}

/**
 * A repository's warm-up was refused a host. The warm-up is over, so the
 * only answers are to save the host, which warms it again, or to reject it.
 */
export function isWarmUpEgress(p: Pick<Permission, 'raw_input'>): boolean {
  return rawTool(p) === 'prepare_egress'
}

/**
 * The request a card shows under "Full request", or null for none. A held
 * call (an approval, an egress ask) is read on its own page, from its owner
 * when that is a peer, so its card shows none; a harness's own permission
 * has no page, so its card shows the whole request.
 */
export function cardRequest(p: Pick<Permission, 'raw_input'>): string | null {
  if (!p.raw_input) return null
  let input: unknown
  try {
    input = JSON.parse(p.raw_input)
  } catch {
    return p.raw_input
  }
  if (isApproval(p)) return null
  return JSON.stringify(input, null, 2)
}

/**
 * The answers to this card that are an admin action on the node holding it
 * (`admin_answer` on the node): allowing a repository setup proposal, a
 * Dockerfile trial or a plugin's install card (and a setup proposal's
 * restart, which allows it too), saving an egress host to the
 * repository, and saving a fetch pattern to the channel's allow list. That
 * node confirms them with its own passkey; a peer showing the card confirms
 * them with the peer's, and the holder takes that only with the operator's
 * word, signed by the operator key.
 */
export function stepUpOptions(p: Pick<Permission, 'raw_input'>): string[] {
  if (!p.raw_input) return []
  try {
    const input = JSON.parse(p.raw_input)
    if (typeof input?.approval_id !== 'string') return []
    if (input.tool === 'repo_setup_propose') return ['allow_once', 'allow_restart']
    if (input.tool === 'repo_setup_try' || input.tool === 'plugin_install') return ['allow_once']
    if (input.tool === 'request_egress' || input.tool === 'prepare_egress') return ['allow_repo']
    if (input.tool === 'web_fetch') return ['allow_channel']
    return []
  } catch {
    return []
  }
}

/**
 * The answers this node leaves to the node holding the card: its step-up
 * answers, while that node is not one this node knows (the node list has not
 * loaded, or the owner has left), since nothing here could confirm them for
 * it. A known peer's are offered: allowing one asks for this node's passkey,
 * and the peer refuses it, saying why, unless it carries the operator's word
 * signed by the operator key. The Home lane and the card both ask this, so the two never
 * disagree.
 */
export function withheldOptions(nodes: NodeInfo[], p: Pick<Permission, 'node_id' | 'raw_input'>): string[] {
  return nodeById(nodes, p.node_id) ? [] : stepUpOptions(p)
}

/** Whether allowing this card is an admin action on a known peer, confirmed
    here with this node's passkey for that peer. */
export function peerAdminCard(nodes: NodeInfo[], p: Pick<Permission, 'node_id' | 'raw_input'>): boolean {
  const owner = nodeById(nodes, p.node_id)
  return !!owner && !owner.is_self && stepUpOptions(p).length > 0
}

/** Whether this is a peer's held call to a plugin's tool (`plugin__tool`),
    whose Allow the peer takes only once its plugin's preview of the call
    has been shown (#1299): the card sends it to its page, which reads the
    preview from the peer, rather than offering Allow itself. */
export function peerPreviewFirst(nodes: NodeInfo[], p: Pick<Permission, 'node_id' | 'raw_input'>): boolean {
  const owner = nodeById(nodes, p.node_id)
  if (!owner || owner.is_self || !p.raw_input) return false
  try {
    const input = JSON.parse(p.raw_input)
    return typeof input?.approval_id === 'string' && typeof input?.tool === 'string' && input.tool.includes('__')
  } catch {
    return false
  }
}

/** Why a held call was asked when only the running policy's age asks it:
 *  the shipped bundle would allow it (the node's `policy_note`). */
export interface PolicyNote {
  text: string
  running: number
  shipped: number
  rule_id: string
  /** This node holds the operator key, so Settings › Policy can apply it. */
  signs_here: boolean
  /** Otherwise the nodes that do. */
  key_holders: string[]
}

export function policyNote(p: Pick<Permission, 'raw_input'>): PolicyNote | null {
  if (!p.raw_input) return null
  try {
    return parsePolicyNote(JSON.parse(p.raw_input)?.policy_note)
  } catch {
    return null
  }
}

/** A `policy_note` as the node sends it, or null for anything else. */
export function parsePolicyNote(n: unknown): PolicyNote | null {
  if (!n || typeof n !== 'object') return null
  const o = n as Record<string, unknown>
  if (typeof o.running !== 'number' || typeof o.shipped !== 'number' || typeof o.rule_id !== 'string') return null
  return {
    text: typeof o.text === 'string' ? o.text : '',
    running: o.running,
    shipped: o.shipped,
    rule_id: o.rule_id,
    signs_here: o.signs_here === true,
    key_holders: Array.isArray(o.key_holders) ? o.key_holders.filter((h): h is string => typeof h === 'string') : [],
  }
}

/** The note in one short line: which versions, and the rule that would
 *  allow it. Where to apply it is the caller's link. */
export function policyNoteLine(n: PolicyNote, tool: string): string {
  return `Asked because policy v${n.running} names no rule for ${tool}; the shipped v${n.shipped} allows it (${n.rule_id})`
}
