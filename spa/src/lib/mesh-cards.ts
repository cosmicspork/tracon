// The node's own cards carried on `@mesh` (#1658): approval rows any listed
// member shows and may answer, decided by the node that raised them.
import type { Permission } from './types'

export const UNLISTED_MEMBER_TOOL = 'mesh_unlisted_member'
export const MESH_ADMIT_TOOL = 'mesh_admit'
export const DEVICE_SIGN_IN_TOOL = 'device_sign_in'
export const DEVICE_STEP_UP_TOOL = 'device_step_up'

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
  const tool = input(p)?.tool
  return (
    tool === UNLISTED_MEMBER_TOOL ||
    tool === MESH_ADMIT_TOOL ||
    tool === DEVICE_SIGN_IN_TOOL ||
    tool === DEVICE_STEP_UP_TOOL
  )
}

/** One window waiting on a device approval, as its card lists it (#1657).
    Never its code: the operator types the one the window shows. */
export interface DeviceRequest {
  id: string
  agent: string | null
  addr: string | null
  created_ms: number
  expires_ms: number
  tries_left: number
}

/** A node's device card: every window waiting to sign in, or one window's
    step-up with what it asks to confirm. */
export interface DeviceCardFacts {
  kind: 'sign-in' | 'step-up'
  requests: DeviceRequest[]
  action: string | null
  summary: string | null
  requester_session: string | null
  requester_delegated_from: string | null
}

function request(a: Record<string, any>): DeviceRequest {
  return {
    id: String(a.id ?? a.request_id ?? ''),
    agent: typeof a.agent === 'string' ? a.agent : null,
    addr: typeof a.addr === 'string' ? a.addr : null,
    created_ms: Number(a.created_ms ?? 0),
    expires_ms: Number(a.expires_ms ?? 0),
    tries_left: Number(a.tries_left ?? 0),
  }
}

/** A device approval's card, or null for any other card. */
export function deviceCard(p: Pick<Permission, 'raw_input'>): DeviceCardFacts | null {
  const v = input(p)
  if (!v || !v.arguments || typeof v.arguments !== 'object') return null
  const a = v.arguments as Record<string, any>
  const text = (k: string) => (typeof a[k] === 'string' ? (a[k] as string) : null)
  if (v.tool === DEVICE_SIGN_IN_TOOL) {
    const list = Array.isArray(a.requests) ? a.requests : []
    return {
      kind: 'sign-in',
      requests: list.filter((r: unknown) => r && typeof r === 'object').map(request),
      action: null,
      summary: null,
      requester_session: null,
      requester_delegated_from: null,
    }
  }
  if (v.tool === DEVICE_STEP_UP_TOOL) {
    return {
      kind: 'step-up',
      requests: [request(a)],
      action: text('action'),
      summary: text('summary'),
      requester_session: text('requester_session'),
      requester_delegated_from: text('requester_delegated_from'),
    }
  }
  return null
}

/** What an answered invitation's card shows (#1653). */
export interface MeshAdmitFacts {
  code: string
  display_code: string
  node_id: string
  name: string
  facts: string
  fingerprint: string | null
  own_fingerprint: string | null
  /** The ordinary channels admitting hands over. */
  channels: string[]
  /** When the joining node stops waiting. */
  deadline_ms: number
  raw: Record<string, unknown>
}

/** An answered invitation's card, or null for any other card. */
export function meshAdmitCard(p: Pick<Permission, 'raw_input'>): MeshAdmitFacts | null {
  const v = input(p)
  if (v?.tool !== MESH_ADMIT_TOOL || !v.arguments || typeof v.arguments !== 'object') return null
  const a = v.arguments as Record<string, any>
  return {
    code: String(a.code ?? ''),
    display_code: String(a.display_code ?? a.code ?? ''),
    node_id: String(a.node_id ?? ''),
    name: String(a.name ?? ''),
    facts: String(a.facts ?? ''),
    fingerprint: typeof a.fingerprint === 'string' ? a.fingerprint : null,
    own_fingerprint: typeof a.own_fingerprint === 'string' ? a.own_fingerprint : null,
    channels: Array.isArray(a.channels) ? a.channels.map(String) : [],
    deadline_ms: Number(a.deadline_ms ?? 0),
    raw: a,
  }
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
