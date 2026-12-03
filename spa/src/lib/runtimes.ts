// Where a session executes, as distinct from the node that supervises it: the
// runtime (podman, apple, kubernetes, digitalocean) and its tier. The node
// records it once placement resolves; a start may name one of the runtimes the
// node offers (`execute_on`). Pure helpers, so the words are tested flat.

import type { NodeInfo, OfferedRuntime, RepoNeeds, Session } from './types'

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

/** The key that sets one of a runtime's limits, as Settings and a refusal name it. */
export function limitKey(runtime: string, what: 'memory' | 'cpu' | 'disk' | 'max_sessions'): string {
  return runtime === 'digitalocean' ? `digitalocean.${what}` : `runtime.${runtime}.${what}`
}

/** A CPU count as a person reads it: `2`, `0.5`. */
function cpus(cpu: number): string {
  return String(Math.round(cpu * 100) / 100)
}

/**
 * What a session gets on `r`, as the pickers show it: `4 CPU · 8 GB · 40 GB disk`,
 * `at least 8 GB` where the sandbox is sized to fit, `no limits of its own`, or
 * `limits unknown` from an older build that says none.
 */
export function limitsLine(r: OfferedRuntime): string {
  if (!r.limits) return 'limits unknown'
  const parts: string[] = []
  if (r.cpu) parts.push(`${r.sized_to_fit ? 'at least ' : ''}${cpus(r.cpu)} CPU`)
  if (r.memory_bytes) parts.push(`${r.sized_to_fit && !r.cpu ? 'at least ' : ''}${memorySize(r.memory_bytes)}`)
  if (r.disk_bytes) parts.push(`${memorySize(r.disk_bytes)} disk`)
  return parts.length ? parts.join(' · ') : 'no limits of its own'
}

/** How many run at once there: `3 at once`, or null for no limit (and when unknown). */
export function atOnce(r: OfferedRuntime): string | null {
  return r.limits && r.max_sessions ? `${r.max_sessions} at once` : null
}

/** A node's figures for its node picker: its default runtime's, or `limits unknown`. */
export function nodeLimits(node: NodeInfo | null | undefined): string {
  const r = defaultRuntime(node)
  if (!r) return 'limits unknown'
  return [limitsLine(r), atOnce(r)].filter(Boolean).join(' · ')
}

/**
 * Why a session on `r` would not get what the repository needs, naming the
 * figure, the need and the key that sets it, as the node refuses it; null
 * when it would, when the node said no figures, or when it is sized to fit.
 */
export function shortOf(r: OfferedRuntime, needs: RepoNeeds | null, nodeName: string, repoName: string): string | null {
  if (!needs || !r.limits || r.sized_to_fit) return null
  const on = `a session on ${nodeName} gets`
  if (needs.memory_bytes && r.memory_bytes && r.memory_bytes < needs.memory_bytes)
    return `${repoName} needs ${memorySize(needs.memory_bytes)}; ${on} ${memorySize(r.memory_bytes)} (${limitKey(r.runtime, 'memory')})`
  if (needs.cpu && r.cpu && r.cpu < needs.cpu)
    return `${repoName} needs ${cpus(needs.cpu)} CPU; ${on} ${cpus(r.cpu)} (${limitKey(r.runtime, 'cpu')})`
  return null
}

/**
 * What a start that leaves the runtime to `node` would do for `needs`: run on
 * its default, go to another runtime that fits (`redirect`, said in amber),
 * or be refused (`blocked`, the default's reason).
 */
export function nodeFit(
  node: NodeInfo | null | undefined,
  needs: RepoNeeds | null,
  repoName: string,
): { redirect: OfferedRuntime | null; blocked: string | null; why: string | null } {
  const fallback = defaultRuntime(node)
  if (!node || !fallback) return { redirect: null, blocked: null, why: null }
  const why = shortOf(fallback, needs, node.name, repoName)
  if (!why) return { redirect: null, blocked: null, why: null }
  const other = offeredRuntimes(node).find((r) => shortOf(r, needs, node.name, repoName) === null) ?? null
  return other ? { redirect: other, blocked: null, why } : { redirect: null, blocked: why, why }
}
