// Administering a peer from this node's Settings: which nodes a page can act
// on, and what a refusal from one says. A peer runs a change from here only
// with the operator's word for it, signed by the operator key this node or
// the mesh's home holds; everything else about the action is the peer's own
// route's (`nodePath` in api.ts).
import { ApiError } from './api'
import { nodeDisplayName } from './names'
import type { NodeInfo } from './types'

export interface NodeChoice {
  /** Empty for this node, as `nodePath` reads it. */
  id: string
  label: string
}

/** This node first, then each peer, by name, saying which are away. */
export function nodeChoices(nodes: readonly NodeInfo[]): NodeChoice[] {
  const self = nodes.find((node) => node.is_self)
  const peers = nodes
    .filter((node) => !node.is_self)
    .map((node) => ({
      id: node.id,
      label: `${nodeDisplayName(nodes, node.id)}${node.reachable ? '' : ' (unreachable)'}`,
    }))
    .sort((a, b) => a.label.localeCompare(b.label))
  return [{ id: '', label: self ? `${nodeDisplayName(nodes, self.id)} (this node)` : 'This node' }, ...peers]
}

/** What a page shows for a failed action on `node`: where nothing here can
    vouch for the operator, which peer refused and what would. */
export function peerFailure(nodes: readonly NodeInfo[], node: string, cause: unknown): string {
  const message = cause instanceof Error ? cause.message : String(cause)
  if (node && cause instanceof ApiError && cause.reason === 'no_operator_key') {
    return `${nodeDisplayName(nodes, node)} takes a change only with the operator's word for it. ${message}`
  }
  return message
}

/** Whether a channel's members push its events to their devices. */
export function notifyEnabled(bindings: Record<string, unknown>): boolean {
  const notify = (bindings.notify ?? {}) as Record<string, unknown>
  if (typeof notify.enabled === 'boolean') return notify.enabled
  // The former bridge configuration used a tray sink to mean no push.
  return typeof notify.sink === 'string' ? notify.sink !== 'tray' : true
}

/** Whether a node refuses external harnesses on a channel (stopped, or
    paused by its own watch). */
export function externalStopped(bindings: Record<string, unknown> | undefined): boolean {
  return bindings?.external_stopped === true || bindings?.external_paused === true
}
