// How a provider's reported capabilities read in the checks list.

import type { CapabilityLine } from './types'

const NAMES: Record<string, string> = {
  runtime_socket: 'runtime socket',
  image_identity: 'image identity',
}

/** `runtime_socket` → `runtime socket`. */
export function capabilityName(capability: string): string {
  return NAMES[capability] ?? capability
}

/**
 * The chip a line wears: `off` for one its check did not establish, `warn`
 * for a value that is itself a caution (a route nobody verified, an open
 * resolver, a reachable runtime socket, an image the node did not name),
 * plain otherwise.
 */
export function capabilityTone(line: CapabilityLine): 'off' | 'warn' | '' {
  if (line.value === null) return 'off'
  if (['unverified', 'provider-open', 'present', 'provider'].includes(line.value)) return 'warn'
  return ''
}

/** Memory as an operator reads it: `630 Mi`, `1.5 Gi`. */
export function memoryWords(bytes: number): string {
  const mi = 1024 * 1024
  const gi = mi * 1024
  if (bytes >= gi) return `${(bytes / gi).toFixed(1).replace(/\.0$/, '')} Gi`
  return `${Math.floor(bytes / mi)} Mi`
}

/** CPU in cores from millicores: `2`, `0.75`. */
export function cpuWords(millis: number): string {
  return String(Number((millis / 1000).toFixed(2)))
}

/**
 * Why a cluster runtime is full or has room, from a placement event's
 * `capacity` or the checks' `room`: the cluster's free and needed figures,
 * the scheduler's refusal of the session's pod, or why the room was not
 * read; a sandbox pool with no node yet has room to wait for
 * (`awaits_node`). Empty for a capacity that carries none of these (a count
 * alone).
 */
export function roomWords(room: Record<string, unknown> | null | undefined): string {
  if (!room) return ''
  if (typeof room.unschedulable === 'string') return `its pod ${room.unschedulable}`
  if (typeof room.unread === 'string') return `its room was not read: ${room.unread}`
  const n = (k: string) => (typeof room[k] === 'number' ? (room[k] as number) : null)
  const [freeCpu, freeMemory, needsCpu, needsMemory] = [n('free_cpu'), n('free_memory'), n('needs_cpu'), n('needs_memory')]
  if (freeCpu === null || freeMemory === null || needsCpu === null || needsMemory === null) return ''
  if (room.awaits_node === true) {
    return `the sandbox pool has no node now, and the cluster's autoscaler adds one when a pod asks; a session and its checks need ${memoryWords(needsMemory)} and ${cpuWords(needsCpu)} CPU`
  }
  if (room.fits === true) {
    return `the cluster has ${memoryWords(freeMemory)} and ${cpuWords(freeCpu)} CPU free; a session and its checks need ${memoryWords(needsMemory)} and ${cpuWords(needsCpu)} CPU`
  }
  if (freeMemory < needsMemory) {
    return `the cluster has ${memoryWords(freeMemory)} free, a session and its checks need ${memoryWords(needsMemory)}`
  }
  return `the cluster has ${cpuWords(freeCpu)} CPU free, a session and its checks need ${cpuWords(needsCpu)} CPU`
}

/** The room line a local runtime shows beside its capabilities. */
export function roomLine(room: Record<string, unknown> | null | undefined): RuntimeLine | null {
  const text = roomWords(room)
  if (!text || !room) return null
  if (typeof room.unread === 'string') {
    return { label: 'room', tone: 'off', text: 'not read', detail: `${room.unread}; placement counts sessions only (the runtime's max_sessions)` }
  }
  return {
    label: 'room',
    tone: room.fits === false ? 'warn' : '',
    text: room.fits === false ? 'full' : 'room for a session',
    detail: room.fits === false ? `${text}: a new session is refused` : text,
  }
}

/** What runs on a runtime on this node's own machine, against its limits. */
export interface Load {
  sessions: number
  max_sessions?: number | null
  checks: number
  max_checks: number
}

/**
 * The lines a runtime on the node's own machine shows in place of a room: sessions
 * and checks running against their limits. The machine is not measured, so
 * these counts are what holds it.
 */
export function loadLines(load: Load | null | undefined): RuntimeLine[] {
  if (!load) return []
  const full = (n: number, max: number | null | undefined) => max != null && n >= max
  const sessionsLimit = load.max_sessions != null ? ` of ${load.max_sessions}` : ''
  return [
    {
      label: 'sessions',
      tone: full(load.sessions, load.max_sessions) ? 'warn' : '',
      text: `${load.sessions}${sessionsLimit} running`,
      detail: load.max_sessions != null ? 'max_sessions' : 'no max_sessions set',
    },
    {
      label: 'checks',
      tone: full(load.checks, load.max_checks) ? 'warn' : '',
      text: `${load.checks} of ${load.max_checks} running`,
      detail: 'max_checks; one more waits in line',
    },
  ]
}

/** One line of where a runtime stands, beside its capabilities in the checks list. */
export interface RuntimeLine {
  label: string
  tone: 'off' | 'warn' | 'bad' | ''
  text: string
  detail?: string
}
