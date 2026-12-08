import { call } from './api'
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
  preview: (toml: string) => call<SignedPolicyBundle>('POST', '/api/admin/policy/preview', { toml }),
  apply: (bundle: SignedPolicyBundle, expected_sha256: string | null, targets: string[]) =>
    call<{ installed: SignedPolicyBundle; rollout: PolicyRollout | null }>('POST', '/api/admin/policy/apply', {
      toml: bundle.toml,
      signature: bundle.signature,
      bundle_sha256: bundle.bundle_sha256,
      expected_sha256,
      targets,
    }),
  retry: (id: string) => call<PolicyRollout>('POST', `/api/admin/policy/rollouts/${encodeURIComponent(id)}/retry`),
}
