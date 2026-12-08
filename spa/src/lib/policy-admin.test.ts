import { describe, expect, test } from 'bun:test'
import { behindNodes, changeSummary, foldRollouts, newerShipped, policyRules, ruleChanges, tomlVersion, retryable, targetLabel, type PolicyRollout, type PolicyRolloutTarget, type PolicyStatus } from './policy-admin'

function status(installed: number | null, shipped: number | undefined): PolicyStatus {
  return {
    installed: installed === null
      ? null
      : {
          toml: '',
          signature: '',
          trust_identity: '',
          bundle_sha256: '',
          policy: { version: installed, rules: [], trusted: true },
        },
    installed_error: null,
    running: { version: installed ?? 0, rule_count: 0, trusted: installed !== null },
    trust_identity: null,
    installation: null,
    rollouts: [],
    signing_key_present: true,
    shipped: shipped === undefined ? undefined : { version: shipped, toml: 'version = 1' },
  }
}

describe('newerShipped', () => {
  test('names a shipped bundle newer than the installed one', () => {
    expect(newerShipped(status(17, 18))).toBe(18)
  })
  test('says nothing when the installed bundle is current or ahead', () => {
    expect(newerShipped(status(18, 18))).toBeNull()
    expect(newerShipped(status(19, 18))).toBeNull()
  })
  test('leaves a node with nothing installed to setup, and an older build alone', () => {
    expect(newerShipped(status(null, 18))).toBeNull()
    expect(newerShipped(status(17, undefined))).toBeNull()
  })
})

function target(status: string, confirmation: PolicyRolloutTarget['confirmation'] = 'unconfirmed'): PolicyRolloutTarget {
  return {
    node_id: 'n',
    status,
    confirmation,
    compatibility: 'unknown_or_legacy',
    detail: null,
    attempts: 0,
    last_sent_ms: null,
    acknowledged_ms: null,
  }
}

function rollout(...targets: PolicyRolloutTarget[]): PolicyRollout {
  return { id: 'r', bundle_sha256: 'h', policy_version: 21, source_node: 's', created_ms: 0, updated_ms: 0, targets }
}

describe('targetLabel', () => {
  test('says queued is not installed, and unqueued will be retried', () => {
    expect(targetLabel(target('sent'))).toBe('Queued at hub, unconfirmed')
    expect(targetLabel(target('offline'))).toBe('Not queued, will retry')
  })
  test('names a settled target by its outcome', () => {
    expect(targetLabel(target('applied', 'applied'))).toBe('Applied')
    expect(targetLabel(target('rejected', 'rejected'))).toBe('Rejected')
    expect(targetLabel(target('superseded', 'superseded'))).toBe('Superseded')
  })
})

describe('retryable', () => {
  test('offers Retry while a target is still unconfirmed', () => {
    expect(retryable(rollout(target('applied', 'applied'), target('offline')))).toBe(true)
    expect(retryable(rollout(target('sent')))).toBe(true)
  })
  test('hides Retry once every target is applied, rejected, or superseded', () => {
    expect(retryable(rollout(
      target('applied', 'applied'),
      target('rejected', 'rejected'),
      target('superseded', 'superseded'),
    ))).toBe(false)
  })
})

describe('foldRollouts', () => {
  const settled = (id: string) => ({ ...rollout(target('applied', 'applied')), id })
  const stuck = (id: string) => ({ ...rollout(target('offline')), id })
  const ids = (list: PolicyRollout[]) => list.map((r) => r.id)
  test('keeps the newest and folds settled older rollouts', () => {
    const { shown, older } = foldRollouts([settled('a'), settled('b'), settled('c')])
    expect(ids(shown)).toEqual(['a'])
    expect(ids(older)).toEqual(['b', 'c'])
  })
  test('keeps an older rollout in view while a target is unconfirmed', () => {
    const { shown, older } = foldRollouts([settled('a'), settled('b'), stuck('c'), settled('d')])
    expect(ids(shown)).toEqual(['a', 'c'])
    expect(ids(older)).toEqual(['b', 'd'])
  })
  test('folds nothing with one rollout or none', () => {
    expect(foldRollouts([settled('a')])).toEqual({ shown: [settled('a')], older: [] })
    expect(foldRollouts([])).toEqual({ shown: [], older: [] })
  })
})

const BEFORE = `# The working agreements.
version = 31

[[rule]]
id = "harness-settings"
verdict = "deny"
kinds = ["write"]
reason = "The harness's settings are the operator's."

# Reads change nothing.
[[rule]]
id = "brokered-reads"
verdict = "allow"
kinds = ["tool"]
matches = [
    "pr_status",
    "issue_read",
]

[[rule]]
id = "old-rule"
verdict = "ask"
kinds = ["bash"]
`

describe('rule changes', () => {
  const after = BEFORE
    .replace('version = 31', 'version = 35')
    .replace('# Reads change nothing.', '# Reads, searches and waits change nothing.')
    .replace('    "issue_read",\n', '    "issue_read",\n    "run_wait",\n    "issue_list",\n')
    .replace(/\[\[rule\]\]\nid = "old-rule"[\s\S]*$/, '[[rule]]\nid = "web-search"\nverdict = "allow"\nkinds = ["tool"]\n')

  test('reads the version and each rule by id, comments left out', () => {
    expect(tomlVersion(after)).toBe(35)
    expect([...policyRules(BEFORE).keys()]).toEqual(['harness-settings', 'brokered-reads', 'old-rule'])
    expect(policyRules(BEFORE).get('brokered-reads')).not.toContain('#')
  })

  test('names the rules added, changed and removed', () => {
    expect(ruleChanges(BEFORE, after)).toEqual({ added: ['web-search'], changed: ['brokered-reads'], removed: ['old-rule'] })
  })

  test('a reworded comment is not a changed rule', () => {
    const reworded = BEFORE.replace('# Reads change nothing.', '# Nothing a read does changes anything.')
    expect(ruleChanges(BEFORE, reworded)).toEqual({ added: [], changed: [], removed: [] })
    expect(changeSummary(BEFORE, reworded)).toBe('No rule changes.')
  })

  test('says tools added to a rule that only gained tools, and counts other changes', () => {
    expect(changeSummary(BEFORE, after)).toBe('+1 rule, −1 rule, 2 tools added to brokered-reads')
    const verdict = BEFORE.replace('verdict = "deny"', 'verdict = "ask"')
    expect(changeSummary(BEFORE, verdict)).toBe('1 rule changed')
  })
})

describe('behindNodes', () => {
  test('is the nodes on another bundle with nothing on its way', () => {
    const node = (node_id: string, standing: 'installed' | 'applied' | 'sending' | 'behind' | 'unknown') =>
      ({ node_id, name: node_id, is_self: standing === 'installed', reachable: true, app_version: null, bundle_sha256: null, version: null, standing })
    const nodes = [node('a', 'installed'), node('b', 'behind'), node('c', 'sending'), node('d', 'applied'), node('e', 'unknown')]
    expect(behindNodes(nodes).map((n) => n.node_id)).toEqual(['b'])
  })
})
