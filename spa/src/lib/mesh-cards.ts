// The node's own cards carried on `@mesh` (#1658): approval rows any listed
// member shows and may answer, decided by the node that raised them.
import type { Permission } from './types'

export const UNLISTED_MEMBER_TOOL = 'mesh_unlisted_member'

/** What an unlisted member's card shows, as its node listed it. */
export interface MeshMemberFacts {
  node_id: string
  fingerprint: string | null
  name: string
  x25519_pub: string
  binding: 'valid' | 'invalid' | 'missing'
  held: { count: number; first_ms: number | null; last_ms: number | null; as_of_ms: number }
  hub: {
    admitted_by: string
    admitted_by_line: string
    admitted_ms: number
    connected: boolean
    last_seen_ms: number | null
    channels: string[]
  }
  /** Whether the raising node admitted it on the hub, so may remove it there. */
  removable: boolean
  /** The arguments as stored, which an allow sends back with `compared`. */
  raw: Record<string, unknown>
}

function input(p: Pick<Permission, 'raw_input'>): { tool?: unknown; arguments?: unknown } | null {
  try {
    const v = JSON.parse(p.raw_input ?? 'null')
    return v && typeof v === 'object' ? v : null
  } catch {
    return null
  }
}

/** Whether this card is one the mesh's own card draws. */
export function isMeshCard(p: Pick<Permission, 'raw_input'>): boolean {
  return input(p)?.tool === UNLISTED_MEMBER_TOOL
}

/** An unlisted member's card, or null for any other card. */
export function meshMemberCard(p: Pick<Permission, 'raw_input'>): MeshMemberFacts | null {
  const v = input(p)
  if (v?.tool !== UNLISTED_MEMBER_TOOL || !v.arguments || typeof v.arguments !== 'object') return null
  const a = v.arguments as Record<string, any>
  const hub = (a.hub ?? {}) as Record<string, any>
  const held = (a.held ?? {}) as Record<string, any>
  const binding = a.binding === 'valid' || a.binding === 'invalid' ? a.binding : 'missing'
  return {
    node_id: String(a.node_id ?? ''),
    fingerprint: typeof a.fingerprint === 'string' ? a.fingerprint : null,
    name: String(a.name ?? ''),
    x25519_pub: String(a.x25519_pub ?? ''),
    binding,
    held: {
      count: Number(held.count ?? 0),
      first_ms: typeof held.first_ms === 'number' ? held.first_ms : null,
      last_ms: typeof held.last_ms === 'number' ? held.last_ms : null,
      as_of_ms: Number(held.as_of_ms ?? 0),
    },
    hub: {
      admitted_by: String(hub.admitted_by ?? ''),
      admitted_by_line: String(hub.admitted_by_line ?? 'not recorded'),
      admitted_ms: Number(hub.admitted_ms ?? 0),
      connected: hub.connected === true,
      last_seen_ms: typeof hub.last_seen_ms === 'number' ? hub.last_seen_ms : null,
      channels: Array.isArray(hub.channels) ? hub.channels.map(String) : [],
    },
    removable: a.removable === true,
    raw: a,
  }
}
