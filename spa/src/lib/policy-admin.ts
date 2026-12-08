import { call, nodePath } from './api'
import type { PolicyRule } from './types'

export interface SignedPolicyBundle {
  toml: string
  signature: string
  trust_identity: string
  bundle_sha256: string
  policy: { version: number; rules: PolicyRule[]; trusted: boolean }
}

export interface PolicyInstallation {
  bundle_sha256: string
  source_node: string | null
  rollout_id: string | null
  applied_ms: number
}

export interface PolicyRolloutTarget {
  node_id: string
  /** pending/offline/sent/applied/rejected/superseded; sent is not an install confirmation. */
  status: string
  /** applied, rejected, superseded, or unconfirmed. */
  confirmation: 'applied' | 'rejected' | 'superseded' | 'unconfirmed'
  /** receipt_capable only after an authenticated receipt; otherwise unknown_or_legacy. */
  compatibility: 'receipt_capable' | 'unknown_or_legacy'
  detail: string | null
  attempts: number
  last_sent_ms: number | null
  acknowledged_ms: number | null
}

export interface PolicyRollout {
  id: string
  bundle_sha256: string
  policy_version: number
  source_node: string
  created_ms: number
  updated_ms: number
  targets: PolicyRolloutTarget[]
}

export interface RunningPolicy {
  version: number
  rule_count: number
  trusted: boolean
}

export interface PolicyStatus {
  /** Independently verified signed files presently installed on disk. */
  installed: SignedPolicyBundle | null
  installed_error: string | null
  /** Policy the current node process uses to decide requests. */
  running: RunningPolicy
  trust_identity: string | null
  installation: PolicyInstallation | null
  rollouts: PolicyRollout[]
  /** Whether this node holds the operator key (the policy key's private half), so can sign. */
  signing_key_present: boolean
  /** The nodes known to hold the operator key, by their hellos. Absent from older builds. */
  key_holders?: { node_id: string; name: string; is_self: boolean }[]
  /** The bundle this build ships. Absent from older builds. */
  shipped?: { version: number; toml: string }
  /** Each node of the mesh and the bundle it runs, this node first. Absent from older builds. */
  nodes?: PolicyNode[]
}

/** Where a node stands against the bundle installed here. */
export type PolicyStanding = 'installed' | 'applied' | 'sending' | 'behind' | 'unknown'

export interface PolicyNode {
  node_id: string
  name: string
  is_self: boolean
  reachable: boolean
  app_version: string | null
  bundle_sha256: string | null
  /** Known only for a bundle this node has seen: installed, rolled out or shipped here. */
  version: number | null
  standing: PolicyStanding
}

/** The nodes running something other than the bundle installed here, with no
 *  delivery of it on the way: what Push sends to. */
export function behindNodes(nodes: PolicyNode[]): PolicyNode[] {
  return nodes.filter((node) => node.standing === 'behind')
}

/** The `version = N` a policy text declares, or null. */
export function tomlVersion(toml: string): number | null {
  const found = /^version\s*=\s*(\d+)/m.exec(toml)
  return found ? Number(found[1]) : null
}

/** Each `[[rule]]` of a policy text by its id, with comments and blank lines
 *  left out, so a reworded comment is not a changed rule. */
export function policyRules(toml: string): Map<string, string> {
  const rules = new Map<string, string>()
  for (const part of toml.split(/^\[\[rule\]\]\s*$/m).slice(1)) {
    const body = part
      .split('\n')
      .filter((line) => line.trim() && !line.trim().startsWith('#'))
      // A rule ends where the next table begins.
      .join('\n')
      .split(/^\[/m)[0]
      .trim()
    const id = /^id\s*=\s*"([^"]+)"/m.exec(body)?.[1]
    if (id) rules.set(id, body)
  }
  return rules
}

/** The strings of an array value in a rule's body (`matches = [...]`). */
function listItems(body: string, key: string): string[] {
  const found = new RegExp(`^${key}\\s*=\\s*\\[([\\s\\S]*?)\\]`, 'm').exec(body)
  if (!found) return []
  return [...found[1].matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((m) => m[1])
}

export interface RuleChanges {
  added: string[]
  changed: string[]
  removed: string[]
}

/** The rule ids `after` adds, changes and removes against `before`. */
export function ruleChanges(before: string, after: string): RuleChanges {
  const a = policyRules(before)
  const b = policyRules(after)
  const changes: RuleChanges = { added: [], changed: [], removed: [] }
  for (const [id, body] of b) {
    if (!a.has(id)) changes.added.push(id)
    else if (a.get(id) !== body) changes.changed.push(id)
  }
  for (const id of a.keys()) if (!b.has(id)) changes.removed.push(id)
  return changes
}

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`

/** The rule changes in a line: `+3 rules, 2 tools added to brokered-reads`.
 *  A changed rule that only gained tools says so; any other change is
 *  counted as changed. */
export function changeSummary(before: string, after: string): string {
  const changes = ruleChanges(before, after)
  const a = policyRules(before)
  const b = policyRules(after)
  const parts: string[] = []
  if (changes.added.length) parts.push(`+${plural(changes.added.length, 'rule')}`)
  if (changes.removed.length) parts.push(`−${plural(changes.removed.length, 'rule')}`)
  let otherwise = 0
  for (const id of changes.changed) {
    const was = a.get(id) ?? ''
    const now = b.get(id) ?? ''
    const gained = listItems(now, 'matches').filter((tool) => !listItems(was, 'matches').includes(tool))
    const lost = listItems(was, 'matches').filter((tool) => !listItems(now, 'matches').includes(tool))
    const strip = (body: string) => body.replace(/^matches\s*=\s*\[[\s\S]*?\]/m, '')
    if (gained.length && !lost.length && strip(was) === strip(now)) {
      parts.push(`${plural(gained.length, 'tool')} added to ${id}`)
    } else {
      otherwise += 1
    }
  }
  if (otherwise) parts.push(`${plural(otherwise, 'rule')} changed`)
  return parts.length ? parts.join(', ') : 'No rule changes.'
}

/** The shipped bundle's version when it is newer than what this node has
 *  installed, else null. With nothing installed, setup offers it instead. */
export function newerShipped(status: PolicyStatus): number | null {
  const shipped = status.shipped?.version
  const installed = status.installed?.policy.version
  return shipped != null && installed != null && shipped > installed ? shipped : null
}

/** What a rollout target's state means for the operator. Queued is not
 *  installed: only a receipt or the peer's signed hello confirms it. */
export function targetLabel(target: PolicyRolloutTarget): string {
  switch (target.confirmation) {
    case 'applied': return 'Applied'
    case 'rejected': return 'Rejected'
    case 'superseded': return 'Superseded'
  }
  if (target.status === 'sent') return 'Queued at hub, unconfirmed'
  if (target.status === 'offline') return 'Not queued, will retry'
  return 'Pending'
}

/** Whether Retry has anything to queue: a target that is neither confirmed,
 *  refused by its receiver, nor superseded by a newer rollout. */
export function retryable(rollout: PolicyRollout): boolean {
  return rollout.targets.some((target) => ['pending', 'sent', 'offline'].includes(target.status))
}

/** Rollout history folded: the newest rollout, plus any older one still
 *  waiting on a target (so a stuck node stays in view), are `shown`; every
 *  other older rollout is `older`. Both keep the node's order, newest first. */
export function foldRollouts(rollouts: PolicyRollout[]): { shown: PolicyRollout[]; older: PolicyRollout[] } {
  const shown: PolicyRollout[] = []
  const older: PolicyRollout[] = []
  rollouts.forEach((rollout, i) => (i === 0 || retryable(rollout) ? shown : older).push(rollout))
  return { shown, older }
}

export const policyAdmin = {
  status: () => call<PolicyStatus>('GET', '/api/admin/policy'),
  initialize: () => call<SignedPolicyBundle>('POST', '/api/admin/policy/initialize', { confirm: true }),
  /** Sign exactly `toml` and install it here, in one request (one passkey
   *  from afar). Refused with 409 when the installed bundle is no longer
   *  `expected_sha256`. */
  apply: (toml: string, expected_sha256: string | null) =>
    call<{ installed: SignedPolicyBundle; rollout: PolicyRollout | null }>('POST', '/api/admin/policy/apply', {
      toml,
      expected_sha256,
    }),
  /** Send the installed bundle to every node that runs another. It is
   *  already signed, and each receiver verifies it: no passkey. */
  push: (expected_sha256: string) =>
    call<PolicyRollout>('POST', '/api/admin/policy/push', { expected_sha256 }),
  /** A peer's own policy status, read through it: its installed bundle, to
   *  diff against this node's. */
  peerStatus: (node: string) => call<PolicyStatus>('GET', nodePath(node, '/api/admin/policy')),
  retry: (id: string) => call<PolicyRollout>('POST', `/api/admin/policy/rollouts/${encodeURIComponent(id)}/retry`),
}
