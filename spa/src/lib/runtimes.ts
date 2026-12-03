// Where a session executes, as distinct from the node that supervises it: the
// runtime (podman, apple, kubernetes, digitalocean) and its tier. The node
// records it once placement resolves; a start may name one of the runtimes the
// node offers (`execute_on`). Pure helpers, so the words are tested flat.

import type { NodeInfo, OfferedRuntime, Session } from './types'

/** A runtime by itself, as a person names it. */
export function runtimeName(runtime: string): string {
  switch (runtime) {
    case 'digitalocean':
      return 'cloud sandbox'
    case 'apple':
      return 'Apple container'
    case 'kubernetes':
      return 'Kubernetes pod'
    default:
      return runtime
  }
}

/** A tier as the operator reads it: `microVM` or `container`. */
export function tierName(tier: string | null | undefined): string {
  if (tier === 'microvm') return 'microVM'
  return tier ?? ''
}

/** Whether a runtime runs off the node, in a sandbox it rents. */
export function isRemote(runtime: string): boolean {
  return runtime === 'digitalocean'
}

/**
 * Where something executes, beside the chip of the node that supervises it:
 * `cloud sandbox`, or `runs here · podman` on this node's own runtime and
 * `runs there · podman` on a peer's.
 */
export function runsOnLabel(runtime: string, onSelf: boolean): string {
  if (isRemote(runtime)) return runtimeName(runtime)
  return `runs ${onSelf ? 'here' : 'there'} · ${runtimeName(runtime)}`
}

/** The runtimes a node offers a start; none from an older build. */
export function offeredRuntimes(node: NodeInfo | null | undefined): OfferedRuntime[] {
  return node?.runtimes ?? []
}

/** What the node picks for a start that names no runtime, when it says. */
export function defaultRuntime(node: NodeInfo | null | undefined): OfferedRuntime | null {
  const offered = offeredRuntimes(node)
  return offered.find((r) => r.default) ?? offered[0] ?? null
}

/** A session's runs-on chip, or null until placement has resolved (and on older rows). */
export function sessionRunsOn(session: Pick<Session, 'node_id' | 'runs_on'>, nodes: NodeInfo[]): string | null {
  if (!session.runs_on) return null
  const onSelf = nodes.find((n) => n.id === session.node_id)?.is_self ?? false
  return runsOnLabel(session.runs_on, onSelf)
}

/** The longer form, for the session's facts: `cloud sandbox · microVM`. */
export function sessionRunsOnDetail(
  session: Pick<Session, 'node_id' | 'runs_on' | 'runs_on_tier'>,
  nodes: NodeInfo[],
): string | null {
  const label = sessionRunsOn(session, nodes)
  if (!label) return null
  const tier = tierName(session.runs_on_tier)
  return tier ? `${label} · ${tier}` : label
}

/**
 * The composer's "runs on" value: the runtime chosen, or, left to the node,
 * what that resolves to now (`cloud sandbox`), or `node decides` when the
 * node does not say.
 */
export function runtimeChoiceText(node: NodeInfo | null | undefined, chosen: string): string {
  if (chosen) return runsOnLabel(chosen, node?.is_self ?? false)
  const fallback = defaultRuntime(node)
  return fallback ? runsOnLabel(fallback.runtime, node?.is_self ?? false) : 'node decides'
}

/**
 * Whether "runs on" is worth a segment: when the node offers a choice, or
 * whenever the node segment shows (the two are read together). A node that
 * offers one runtime, or an older one that says nothing, leaves no choice.
 */
export function runtimeVisible(node: NodeInfo | null | undefined, nodeSegmentShown: boolean): boolean {
  const offered = offeredRuntimes(node).length
  return offered > 1 || (nodeSegmentShown && offered > 0)
}

/**
 * Where a fork or a move may go, as one list of node and runtime together:
 * each node first with its own placement deciding, then each runtime it
 * offers. `value` is `node|runtime`, `runtime` empty for "let it decide".
 */
export interface Destination {
  value: string
  nodeId: string
  runtime: string
  label: string
}

export function destinations(nodes: NodeInfo[]): Destination[] {
  const out: Destination[] = []
  for (const node of nodes) {
    const name = node.is_self ? 'this node' : node.name
    const offered = offeredRuntimes(node)
    const fallback = defaultRuntime(node)
    out.push({
      value: `${node.id}|`,
      nodeId: node.id,
      runtime: '',
      label: fallback ? `${name} · let it decide (now ${runsOnLabel(fallback.runtime, node.is_self)})` : name,
    })
    if (offered.length > 1) {
      for (const r of offered) {
        out.push({
          value: `${node.id}|${r.runtime}`,
          nodeId: node.id,
          runtime: r.runtime,
          label: `${name} · ${runsOnLabel(r.runtime, node.is_self)}`,
        })
      }
    }
  }
  return out
}

/** A size as the node says it in an out-of-memory end: `2 GB`, `1.5 GB`, `512 MB`. */
export function memorySize(bytes: number): string {
  const GB = 2 ** 30
  if (bytes >= GB) {
    const tenths = Math.round((bytes * 10) / GB)
    return tenths % 10 === 0 ? `${tenths / 10} GB` : `${Math.floor(tenths / 10)}.${tenths % 10} GB`
  }
  return `${Math.round(bytes / 2 ** 20)} MB`
}

/** Whether a session ended because its sandbox ran out of memory, as the node words it. */
export function outOfMemory(lastError: string | null | undefined): boolean {
  return !!lastError && lastError.includes('killed: out of memory')
}

/**
 * Where an out-of-memory session can start again: the runtimes its node
 * offers other than the one it ran on, each with the memory it gives a
 * sandbox when the node says, the largest first.
 */
export function roomierRuntimes(
  node: NodeInfo | null | undefined,
  ranOn: string | null | undefined,
): { runtime: string; label: string }[] {
  return offeredRuntimes(node)
    .filter((r) => r.runtime !== ranOn)
    .sort((a, b) => (b.memory_bytes ?? 0) - (a.memory_bytes ?? 0))
    .map((r) => ({
      runtime: r.runtime,
      label: `${runsOnLabel(r.runtime, node?.is_self ?? false)}${r.memory_bytes ? ` · ${memorySize(r.memory_bytes)}` : ''}`,
    }))
}

/** The parts of a `destinations` value. */
export function parseDestination(value: string): {
  nodeId: string
  runtime: string
} {
  const at = value.indexOf('|')
  if (at < 0) return { nodeId: value, runtime: '' }
  return { nodeId: value.slice(0, at), runtime: value.slice(at + 1) }
}
