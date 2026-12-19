import { expect, test } from 'bun:test'
import { generatedName } from './names'
import { readFileSync } from 'node:fs'
import {
  eventLine,
  fallbackLine,
  gitFetchLine,
  SILENT,
  groupLog,
  missingContext,
  missingLine,
  orientationLine,
  queuedDeliveries,
  queuedStatus,
  groupRunning,
  policyLine,
  providerErrorLine,
  repetitionHint,
  repetitionLine,
  sessionImage,
  usageMismatchLine,
  usageUnmeteredLine,
  worktreeLine,
  worktreeOrigin,
} from './log'
import type { Event } from './types'
import { formatTokens } from './format'
import { runChips, turnChips, turnSummary } from './timeline'

let seq = 0
function ev(kind: string, ref_id: string | null = null, payload: Record<string, unknown> = {}): Event {
  seq += 1
  return { seq, node_id: 'n', session_id: 's', kind, ref_id, payload, at_ms: 0, mono_ms: seq }
}

test('consecutive tool calls fold into one group', () => {
  const log = groupLog([
    ev('user_prompt'),
    ev('tool_call', 'a', { kind: 'read' }),
    ev('tool_result', 'a', { status: 'completed' }),
    ev('tool_call', 'b', { kind: 'read' }),
    ev('tool_result', 'b', { status: 'completed' }),
    ev('message'),
  ])
  expect(log.map((l) => l.kind)).toEqual(['leaf', 'tools', 'leaf'])
  expect(log[1].tools!.length).toBe(2)
  expect(groupRunning(log[1].tools!)).toBe(false)
})

test('a group is running while a call lacks its result, and stops when it lands', () => {
  const running = groupLog([ev('tool_call', 'a', { kind: 'execute' })])
  expect(groupRunning(running[0].tools!)).toBe(true)
  const done = groupLog([ev('tool_call', 'a', { kind: 'execute' }), ev('tool_result', 'a', { status: 'completed' })])
  expect(groupRunning(done[0].tools!)).toBe(false)
})

test('a permission request breaks the group at its true position', () => {
  const log = groupLog([
    ev('tool_call', 'a', { kind: 'execute' }),
    ev('permission_request', 'p1'),
    ev('tool_result', 'a', { status: 'completed' }),
    ev('tool_call', 'b', { kind: 'execute' }),
  ])
  expect(log.map((l) => l.kind)).toEqual(['tools', 'leaf', 'tools'])
  // The result still lands on its call even across the break.
  expect(log[0].tools![0].result).toBeDefined()
})

test('the run chips count by kind and report failures', () => {
  const log = groupLog([
    ev('tool_call', 'a', { kind: 'read' }),
    ev('tool_result', 'a', { status: 'completed' }),
    ev('tool_call', 'b', { kind: 'read' }),
    ev('tool_result', 'b', { status: 'completed' }),
    ev('tool_call', 'c', { kind: 'execute' }),
    ev('tool_result', 'c', { status: 'failed' }),
  ])
  const { chips, failed } = runChips(log[0].tools!)
  expect(chips.map((c) => [c.icon, c.count])).toEqual([
    ['read', 2],
    ['execute', 1],
  ])
  expect(failed).toBe(1)
})

test("a call's policy allow does not split the run, and names what the call did", () => {
  // Claude Code's order since every call got a policy record: call, the
  // harness's own allow, result. The asked path's allow has no call id.
  const log = groupLog([
    ev('tool_call', 'a', { kind: 'other' }),
    ev('policy_allowed', null, { decided_by: 'harness', policy: 'allow', kind: 'read', tool_call_id: 'a' }),
    ev('tool_result', 'a', { status: 'completed' }),
    ev('tool_call', 'b', { kind: 'other' }),
    ev('policy_allowed', null, { kind: 'execute', rule: 'boundary-shell' }),
    ev('usage'),
    ev('tool_result', 'b', { status: 'failed' }),
    ev('tool_call', 'c', { kind: 'other' }),
    ev('policy_allowed', null, { kind: null, rule: 'node-tool' }),
    ev('tool_result', 'c', { status: 'completed' }),
  ])
  expect(log.map((l) => l.kind)).toEqual(['tools'])
  expect(log[0].tools!.length).toBe(3)
  const { chips, failed } = runChips(log[0].tools!)
  expect(chips.map((c) => [c.icon, c.count])).toEqual([
    ['read', 1],
    ['execute', 1],
    ['other', 1],
  ])
  expect(failed).toBe(1)
})

test('a call the policy would have asked about stays in view', () => {
  const log = groupLog([
    ev('tool_call', 'a', { kind: 'other' }),
    ev('policy_allowed', null, { decided_by: 'harness', policy: 'ask', rule: 'harness', title: 'Bash: git push' }),
    ev('tool_result', 'a', { status: 'completed' }),
    ev('tool_call', 'b', { kind: 'other' }),
  ])
  expect(log.map((l) => l.kind)).toEqual(['tools', 'leaf', 'tools'])
  expect(policyLine(log[1].event!)).toBe('ran without asking · the policy would have asked (harness) · Bash: git push')
})

test('a policy refusal reads as one', () => {
  expect(policyLine(ev('policy_denied', null, { title: 'Write: .git/config', reason: 'Git internals are the node’s.' }))).toBe(
    'refused by policy · Write: .git/config · Git internals are the node’s.',
  )
})

test('an orphan tool_result is kept as a leaf', () => {
  const log = groupLog([ev('tool_result', 'ghost', { status: 'completed' })])
  expect(log[0].kind).toBe('leaf')
})

test('a provider error reads as a retry in progress', () => {
  expect(providerErrorLine({ provider: 'anthropic', status: 429, message: 'Error', attempt: 2 })).toBe(
    'anthropic answered 429 · Error · harness retrying · attempt 2',
  )
  // The first attempt needs no number, and a harness notice may carry neither
  // a status nor a message.
  expect(providerErrorLine({ provider: 'anthropic', status: 429, attempt: 1 })).toBe(
    'anthropic answered 429 · harness retrying',
  )
  expect(providerErrorLine({})).toBe('the provider refused the call · harness retrying')
})

test('repetition reads as a signal to look at, not as a verdict', () => {
  expect(repetitionLine({ count: 3, title: 'run just test' })).toBe(
    'same call 3× in a row · run just test',
  )
  expect(repetitionLine({})).toBe('same call 0× in a row · the same tool call')
})

test('the worktree line says the workspace is prepared, and only what needs the operator', () => {
  // A workspace imported into a runtime volume: where it came from is folded.
  const imported = { branch: 'feat/tracon-991d226c9df2', source: 'imported', volume: 'tracon-workspace-991d226c9df2', workspace_id: '991d226c9df2' }
  expect(worktreeLine(imported)).toBe('workspace prepared')
  expect(worktreeOrigin(imported)).toBe('imported · on feat/tracon-991d226c9df2 · volume tracon-workspace-991d226c9df2')
  expect(worktreeLine({ branch: 'feat/x', source: 'resumed', volume: 'tracon-workspace-abc' })).toBe('workspace resumed')
  // A source this does not know still reads as words, not as a field name.
  expect(worktreeOrigin({ branch: 'feat/x', source: 'host_worktree' })).toBe('host worktree · on feat/x')
  // A session on an empty repository says so, with no commit to come from.
  expect(worktreeOrigin({ branch: 'main', source: 'empty repository', base: null, volume: 'v' })).toBe(
    'empty repository · on main · volume v',
  )
  // A host worktree, which names its path and the base it started from.
  expect(
    worktreeOrigin({ path: '/var/lib/tracon/worktrees/orbit', branch: 'feat/x', base: 'origin/main', main_checkout_dirty: false }),
  ).toBe('host worktree · /var/lib/tracon/worktrees/orbit · on feat/x · from origin/main')
  expect(worktreeLine({ path: '/w/orbit', branch: 'feat/x', base: 'origin/main', main_checkout_dirty: true })).toBe(
    'workspace prepared · main checkout is dirty and was left alone',
  )
  expect(worktreeLine({})).toBe('workspace prepared')
  expect(worktreeOrigin({})).toBe('')
  // A managed clone that could not be fetched says its base is stale.
  expect(
    worktreeLine({
      branch: 'feat/x',
      source: 'imported',
      synced: { source_ref: 'origin/main', stale: 'stale: last fetched at 2026-10-07 12:00 UTC; the fetch failed: x' },
    }),
  ).toBe('workspace prepared · stale: last fetched at 2026-10-07 12:00 UTC; the fetch failed: x')
  expect(worktreeLine({ source: 'imported', synced: { stale: null } })).toBe('workspace prepared')
})

test('the start line says which image the harness is in only when it matters', () => {
  expect(sessionImage({ image: 'localhost/tracon-repo-app-claude@sha256:abc' })).toBe(
    " · in the repository's image",
  )
  expect(sessionImage({ image: null, image_note: 'podman build exited 1' })).toBe(
    " · in the harness image: podman build exited 1",
  )
  expect(sessionImage({ image: null, image_note: null })).toBe('')
  expect(sessionImage({})).toBe('')
  // With harnesses from the bundle: the stock base, a repository's image, or
  // the snapshot prepared from one.
  const base = 'ghcr.io/cosmicspork/tracon-sandbox-base@sha256:abc'
  expect(sessionImage({ image: base, image_source: 'stock base' })).toBe('')
  expect(sessionImage({ image: base, image_source: 'stock base', image_note: 'no builder' })).toBe(
    ' · on the stock base: no builder',
  )
  expect(sessionImage({ image: 'repo@sha256:abc', image_source: 'repository image' })).toBe(
    " · in the repository's image",
  )
  expect(
    sessionImage({ image: 'localhost/tracon-snapshot-app@sha256:d6cc', image_source: 'prepared snapshot' }),
  ).toBe(" · from the repository's prepared snapshot")
  expect(sessionImage({ image: 'sprites', image_source: "runtime's own image" })).toBe(
    " · in the runtime's own image",
  )
  // An older node's session on DigitalOcean, in the image given for it.
  expect(sessionImage({ image: 'registry.example/sandbox@sha256:aa', image_source: 'operator image' })).toBe(
    " · in the operator's image",
  )
})

test('the repetition hint stands only until the harness moves on', () => {
  const signal = ev('repetition', null, { count: 3, title: 'run just test' })
  expect(repetitionHint([ev('tool_call'), signal])).toBe(
    'same call 3× in a row · run just test',
  )
  // A turn ending, a pause or a resume all end the run it was describing.
  expect(repetitionHint([signal, ev('turn_end')])).toBeNull()
  expect(repetitionHint([signal, ev('session_paused')])).toBeNull()
  expect(repetitionHint([])).toBeNull()
})

test('a usage disagreement shows both numbers and what was charged', () => {
  expect(
    usageMismatchLine({
      gateway: { tokens: 10000, requests: 4 },
      harness: { tokens: 12 },
      charged_tokens: 10000,
    }),
  ).toBe('usage disagrees · gateway 10k · harness 12 · charged 10k')
  // A harness that said nothing is not a harness that said zero.
  expect(usageMismatchLine({ gateway: { tokens: 50 }, harness: { tokens: null }, charged_tokens: 50 })).toBe(
    'usage disagrees · gateway 50 · harness reported nothing · charged 50',
  )
})

test('an unmetered turn is named as unknown, never as zero', () => {
  const line = usageUnmeteredLine({ gateway: { tokens: 0, requests: 3 } })
  expect(line).toContain('3 model calls')
  expect(line).toContain('unknown rather than zero')
  expect(usageUnmeteredLine({ gateway: { requests: 1 } })).toContain('1 model call')
})

test('an orientation that lost context names how many pieces, not just that it was cut', () => {
  const payload = {
    chars: 22812,
    trimmed: true,
    missing: [
      { what: 'guide "Workspace" (`guide-workspace`)', partial: true, chars: 8000, fetch: 'call `doc_read` for `guide-workspace`' },
      { what: 'guide "Release" (`guide-release`)', partial: false, chars: 16000, fetch: 'call `doc_read` for `guide-release`' },
    ],
  }
  expect(orientationLine(payload)).toBe('orientation · 23k chars · 2 pieces not included in full')
  expect(orientationLine({ chars: 900 })).toBe('orientation · 900 chars')
  expect(orientationLine({ chars: 1, missing: [{ what: 'the diff', partial: true, chars: 40 }] })).toContain(
    '1 piece not included in full',
  )

  // Each omission names the document and how to fetch it: an operator cannot
  // act on "something was trimmed".
  const [cut, absent] = missingContext(payload)
  expect(missingLine(cut)).toBe(
    'guide "Workspace" (`guide-workspace`) cut short, 8k chars — call `doc_read` for `guide-workspace`',
  )
  expect(missingLine(absent)).toContain('not included, 16k chars')
  expect(missingLine({ what: '3 more directives and facts', partial: false, chars: 8000 })).toBe(
    '3 more directives and facts not included, 8k chars',
  )
})

test('an orientation event from an older node carries no omissions', () => {
  expect(missingContext({ chars: 100, trimmed: false })).toEqual([])
  expect(missingContext({ missing: 'not a list' })).toEqual([])
  expect(missingContext({ missing: [null, 7, { what: 'the plan', partial: true, chars: 5 }] })).toHaveLength(1)
  expect(orientationLine({ chars: 100, trimmed: true })).toBe('orientation · 100 chars · trimmed')
  expect(orientationLine({ chars: 100, trimmed: false })).toBe('orientation · 100 chars')
})

// Every kind the node writes to a session's log, read from the Rust module
// that names them, so a kind added there without a line here fails this test
// rather than printing as a bare identifier.
function nodeEventKinds(): string[] {
  const rust = readFileSync(new URL('../../../node/src/session/state.rs', import.meta.url), 'utf8')
  const start = rust.indexOf('pub mod event_kind {')
  const end = rust.indexOf('\n}\n', start)
  expect(start).toBeGreaterThan(-1)
  return [...rust.slice(start, end).matchAll(/pub const [A-Z_]+: &str = "([a-z_]+)";/g)].map((m) => m[1])
}

// The kinds Log.svelte gives markup of its own, and the ones lib/timeline.ts
// draws as a header, an ask's card or a milestone row.
function markedUpKinds(): Set<string> {
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8')
  const source = read('../components/Log.svelte') + read('./timeline.ts')
  return new Set([...source.matchAll(/(?:e\??\.kind === |case )'([a-z_]+)'/g)].map((m) => m[1]))
}

test('every event kind the node records has a line of its own', () => {
  const kinds = nodeEventKinds()
  // A sanity floor: a parse that found nothing would pass vacuously.
  expect(kinds.length).toBeGreaterThan(40)
  expect(kinds).toContain('provider_exhausted')
  const markup = markedUpKinds()
  // Tool calls fold into groups; the silent kinds render nothing on purpose.
  const handled = (kind: string) =>
    kind === 'tool_call' || SILENT.has(kind) || markup.has(kind) || eventLine(ev(kind)) !== null
  expect(kinds.filter((k) => !handled(k))).toEqual([])
})

test('each 0.29.0 kind reads as a sentence, not its name', () => {
  const lines: [string, Record<string, unknown>, string][] = [
    ['service', { name: 'postgres', container: 'c', state: 'ready' }, 'service postgres ready'],
    ['service', { name: 'postgres', state: 'failed', detail: 'did not answer on 5432 within 30s' }, 'service postgres failed · did not answer on 5432 within 30s'],
    ['published', { url: 'https://github.com/o/r/pull/418', review_id: 'rev-1' }, 'published · o/r/pull/418'],
    ['change_ready', { review_id: 'rev-1', number: 418, ready: true, by: 'operator' }, 'change #418 marked ready · by the operator'],
    ['change_ready', { review_id: 'rev-1', number: 418, ready: false, by: 'reviewer', reason: 'a blocking finding' }, 'change #418 turned back into a draft · by the reviewer · a blocking finding'],
    ['session_suspended', { idle_ms: 1_800_000 }, 'suspended · idle 30m after publishing'],
    ['session_suspended', { idle_ms: 300_000, waiting_on: [{ tool: 'question_status', id: 'q' }], reason: 'nobody started it by hand' }, 'suspended · nobody started it by hand'],
    ['session_suspended', { waiting_on: [] }, 'suspended · waiting on you'],
    ['sandbox_paused', { idle_ms: 1_800_000, frees: 'cpu' }, 'sandbox paused · idle 30m after publishing · everything in it kept'],
    ['sandbox_paused', { waiting_on: [{ tool: 'question_status', id: 'q' }], frees: 'cpu' }, 'sandbox paused · waiting on you · everything in it kept'],
    ['sandbox_brought_back', { why: 'a prompt', paused_ms: 600_000 }, 'sandbox brought back · for a prompt · after 10m'],
    ['sandbox_brought_back', { why: 'the session being carried on', paused_ms: 600_000, restarted: true }, 'sandbox brought back · for the session being carried on · after 10m · its harness started again after the node restarted'],
    ['sandbox_released', { reason: 'cap', why: 'it was put away for 1h ([sandbox] paused_secs)' }, 'sandbox released · it was put away for 1h ([sandbox] paused_secs)'],
    ['sandbox_released', { reason: 'cannot_pause', why: 'its runtime cannot put a sandbox away' }, 'sandbox released · its runtime cannot put a sandbox away'],
    ['session_message', { direction: 'out', to: { session_id: 's2', name: 'audit/docs' }, text: 'The default is 5.' }, 'message to audit/docs · “The default is 5.”'],
    ['session_message', { direction: 'in', from: { session_id: 's1', name: 'quiet-heron' }, text: 'Which is it?' }, 'message from an agent · session quiet-heron · “Which is it?” · not from you, and it grants nothing'],
    ['session_message', { direction: 'in', from: { name: 'laptop' }, text: 'hi' }, 'message from an agent · laptop, your own harness · “hi” · not from you, and it grants nothing'],
    ['session_started_by_agent', { by: 'quiet-heron', by_session_id: 's1' }, 'started by an agent · quiet-heron'],
    ['ci_follow_up', { outcome: 'reopened', checks: ['node'], count: 1, max: 2 }, 'CI failed on `node` · reopened · follow-up 1 of 2'],
    ['ci_follow_up', { outcome: 'refused', checks: ['node'], count: 2, max: 2, reason: 'its workspace is gone' }, 'CI failed on `node` · follow-up 2 of 2 · its workspace is gone'],
    ['ci_follow_up', { outcome: 'capped', checks: ['node', 'spa'], reason: '2 follow-ups made' }, 'CI failed on `node`, `spa` · 2 follow-ups made'],
    ['session_paused', { source: 'operator', reason: 'operator paused the session' }, 'paused by the operator'],
    ['session_paused', { source: 'watchdog', reason: '3 failed tool calls in a row' }, 'paused by the node · 3 failed tool calls in a row'],
    ['session_paused', { source: 'exhausted', reason: 'anthropic is exhausted (…)' }, 'paused · its provider is exhausted'],
    [
      'session_paused',
      { source: 'budget', reason: 'reached its token budget: 1500 of 1000 tokens; raise the budget to carry on' },
      'paused · reached its token budget: 1500 of 1000 tokens; raise the budget to carry on',
    ],
    ['budget_changed', { from: 1000, to: 6000, tokens_used: 1500 }, 'budget raised · 1k → 6k tokens'],
    ['budget_changed', { from: 2_000_000, to: 0, tokens_used: 1500 }, 'budget removed · 2M → no budget'],
    ['budget_changed', { from: 0, to: 4_000_000, tokens_used: 1500 }, 'budget set · no budget → 4M tokens'],
    ['session_resumed', { source: 'wake', reason: "the provider's limit has reset" }, "resumed by the node · the provider's limit has reset"],
    ['session_resumed', { source: 'operator', reason: 'operator resumed the session' }, 'resumed by the operator'],
    ['exhaustion_boundary', { boundary_seq: 42, outcome: 'waiting' }, 'the cut-off turn has settled · the work resumes from here'],
    ['exhaustion_wake', { outcome: 'resumed' }, "the provider's limit reset · resumed"],
    ['exhaustion_wake', { outcome: 'held', note: 'The node did not carry on: no model.' }, 'held for you · The node did not carry on: no model.'],
    ['approval_settled', { tool: 'pr_merge', state: 'succeeded', reason: 'x' }, 'approved call succeeded · pr_merge'],
    ['approval_settled', { tool: 'pr_merge', state: 'failed', reason: 'not mergeable' }, 'approved call failed · pr_merge · not mergeable'],
    ['approval_settled', { tool: 'plugin_card', state: 'withdrawn', withdrawn_by: 'plugin:hoja', reason: 'decided in its page' }, 'card withdrawn · by plugin hoja · decided in its page'],
    ['candidate_verified', { candidate_id: 'c', head_sha: '8c4be91f03a2d6e7b5c1', reused: true }, 'checks passed · at 8c4be91f03a2 · evidence reused'],
    ['review_decision', { source: 'operator', review_id: 'r', decision: 'approved', waiting_ms: 720_000 }, 'review approved · by the operator · after 12m waiting'],
    ['review_decision', { decision: 'revise', waiting_ms: 5000 }, 'review sent back with notes · by the operator · after 5s waiting'],
    ['review_taken_over', { review_id: 'r', state: 'revising', from_session: '0b1c2d3e-4f50', to_session: 's2' }, `review sent back for changes taken over · from ${generatedName('session', '0b1c2d3e-4f50')}`],
    ['review_taken_over', { review_id: 'r', state: 'new' }, 'open review taken over'],
    ['moved', { to_session: '0b1c2d3e-4f50', to_node: 'n', transfer_id: 't' }, `moved to another node · continues as ${generatedName('session', '0b1c2d3e-4f50')}`],
    ['forked', { to_session: '0b1c2d3e-4f50', to_node: 'n', branch: 'feat/x-fork', head_sha: 'abc' }, `forked · as ${generatedName('session', '0b1c2d3e-4f50')} · on feat/x-fork`],
    [
      'review_decision',
      { source: 'operator', review_id: 'r', decision: 'approved', reconciled: 'https://forge.test/pull/7' },
      'review recorded as published · at https://forge.test/pull/7 · by the operator',
    ],
    ['uncertain', { reason: 'the prompt never reported', refusing: 'prompt' }, 'outcome unknown · the prompt never reported · new prompts refused until it settles'],
    ['uncertain', { cleared: 'the turn ended' }, 'outcome settled · the turn ended'],
    ['pty_opened', { phase: 'spawn', command: 'bash', args: ['-l'], cwd: '/w' }, 'terminal opened · bash -l · in /w · what is typed in it is not recorded'],
    ['pty_closed', { phase: 'detached', duration_ms: 65_000 }, 'terminal detached · after 1m'],
    ['abandoned', { reason: 'item closed', summary: 'superseded by #12' }, 'abandoned · superseded by #12'],
    [
      'web_fetched',
      { url: 'https://a.test/x', final_url: 'https://a.test/y', status: 200, sha256: '0123456789abcdef', decided_by: 'operator' },
      'fetched https://a.test/x · → https://a.test/y · 200 · sha256 01234567 · the operator allowed it',
    ],
    ['web_fetched', { url: 'https://a.test/x', error: 'more than 5 redirects' }, 'fetch failed · https://a.test/x · more than 5 redirects'],
    ['web_searched', { provider: 'kagi', query: 'serde', status: 'ok', results: 2, usd: 0.025 }, 'searched Kagi for “serde” · 2 results · $0.025'],
    ['web_searched', { provider: 'duckduckgo', query: 'serde', status: 'ok', results: 1, usd: 0 }, 'searched DuckDuckGo for “serde” · 1 result'],
    [
      'web_searched',
      { provider: 'kagi', query: 'serde', status: 'rate_limited', error: 'Kagi is rate limiting or challenging the node; try again later' },
      'search failed · “serde” · Kagi is rate limiting or challenging the node; try again later',
    ],
    ['placement', { decision: 'place', provider: 'podman' }, 'runs on this node (podman)'],
    ['placement', { decision: 'refuse', reason: 'dns is provider-open' }, 'no sandbox provider can take it · dns is provider-open'],
    ['placement', { for: 'checks', decision: 'place', provider: 'podman' }, 'checks run on this node'],
    // An older node's, from when it could place work on DigitalOcean.
    ['placement', { decision: 'place', provider: 'digitalocean', approval_id: 'a1' }, 'runs on DigitalOcean'],
    ['placement', { decision: 'ask', offer: 'digitalocean', reason: 'the gateway is down' }, 'asked whether to run on DigitalOcean · the gateway is down'],
    ['placement', { for: 'checks', decision: 'place', provider: 'digitalocean', short: 'kubernetes evicted it' }, 'checks ran on DigitalOcean · kubernetes evicted it'],
    ['placement', { for: 'checks', decision: 'refuse', reason: 'dns is provider-open', short: 'kubernetes evicted it' }, 'checks run on this node · in its line: kubernetes evicted it'],
  ]
  for (const [kind, payload, text] of lines) expect(eventLine(ev(kind, null, payload))?.text).toBe(text)
})

test('a published line links the forge, and a continued wake links the new session', () => {
  const published = eventLine(ev('published', null, { url: 'https://github.com/o/r/pull/418' }))!
  expect(published.href).toBe('https://github.com/o/r/pull/418')
  expect(published.tone).toBe('ok')
  const wake = eventLine(ev('exhaustion_wake', null, { outcome: 'continued', continued_by: '0b1c2d3e-4f50', model: 'openai/gpt-5' }))!
  expect(wake.text).toBe('continued in a new session · on openai/gpt-5')
  expect(wake.href).toBe('/sessions/0b1c2d3e-4f50')
  expect(wake.link).toBe(generatedName('session', '0b1c2d3e-4f50'))
  expect(wake.id).toBe('0b1c2d3e-4f50')
})

test('the exhaustion line says what refused and what happens next', () => {
  const held = eventLine(
    ev('provider_exhausted', null, { policy: 'pause', outcome: 'held', provider: 'anthropic', reason: 'usage limit reached', note: 'no fallback' }),
  )!
  expect(held.text).toBe('anthropic is exhausted · usage limit reached · waiting for you · no fallback')
  const falling = eventLine(ev('provider_exhausted', null, { outcome: 'falling_back', provider: 'anthropic', fallback: 'openai/gpt-5' }))!
  expect(falling.text).toBe('anthropic is exhausted · carrying on with openai/gpt-5 from where it stopped')
})

test('a kind nobody taught the log still reads as words with its short fields', () => {
  expect(eventLine(ev('brand_new_kind'))).toBeNull()
  const line = fallbackLine(ev('brand_new_kind', null, { name: 'postgres', nested: { a: 1 }, ready: true, count: 3, extra: 'x' }))
  expect(line.text).toBe('brand new kind · name postgres · ready true · count 3')
  expect(line.tone).toBe('sys')
})

test("a check run's preparation reads as itself, and a failed one names its command and the checks it kept from running", () => {
  expect(eventLine(ev('check_prepared', null, { ok: true, ms: 11_200 }))).toEqual({
    text: 'dependencies prepared · once for this run · 11s',
    tone: 'mark',
  })
  const failed = {
    ok: false,
    ms: 4_000,
    reason: 'preparation failed: `composer install` (exit 100)',
    command: 'composer install',
    exit: 100,
    not_run: ['./vendor/bin/pint --test', './vendor/bin/pest'],
  }
  expect(eventLine(ev('check_prepared', null, failed))).toEqual({
    text: 'preparation failed: `composer install` (exit 100) · no check was run: ./vendor/bin/pint --test, ./vendor/bin/pest · 4s',
    tone: 'crit',
  })
  // Recorded before a failure carried its reason: still never a check's.
  expect(eventLine(ev('check_prepared', null, { ok: false, ms: 0 }))).toEqual({
    text: 'preparation failed · no check was run · 0s',
    tone: 'crit',
  })
})

test("a workspace's preparation reads as what it did and what it cost the start", () => {
  const commands = ['cargo fetch --locked', 'cd spa && bun install --frozen-lockfile']
  const lines: [Record<string, unknown>, string, string][] = [
    [{ outcome: 'prepared', commands, ms: 11_200 }, 'workspace prepared · cargo fetch --locked · cd spa && bun install --frozen-lockfile · 11s', 'mark'],
    [{ outcome: 'from_snapshot', commands, ms: 0, commit: 'd8e2d1ec4f0a' }, 'workspace prepared · from the snapshot of d8e2d1ec · 0s', 'mark'],
    [{ outcome: 'failed', commands, ms: 4_000, detail: 'preparation `cargo fetch --locked` failed (exit 101)' }, 'workspace not prepared · preparation `cargo fetch --locked` failed (exit 101) · the session started without it · 4s', 'crit'],
    [{ outcome: 'failed', commands, ms: 127_408, detail: "take the prepared tree back: taking the trees back ran out of the preparation's time (1155s left when it began); the session starts without it." }, "workspace not prepared · take the prepared tree back: taking the trees back ran out of the preparation's time (1155s left when it began) · the session started without it · 2m", 'crit'],
    [{ outcome: 'failed', commands, ms: 4_000 }, 'workspace not prepared · preparation failed · the session started without it · 4s', 'crit'],
    [{ outcome: 'timed_out', commands, ms: 2_400_000, timeout_secs: 2400 }, 'workspace not prepared · timed out after 40m · the session started without it', 'crit'],
    [{ outcome: 'cancelled', commands, ms: 900, reason: 'the session was stopped' }, 'workspace preparation stopped · the session was stopped', 'mark'],
    [{ outcome: 'not_run', commands, ms: 0, reason: "the session runs in the harness's own image, not its repository's" }, "workspace not prepared · the session runs in the harness's own image, not its repository's", 'sys'],
  ]
  for (const [payload, text, tone] of lines) {
    expect(eventLine(ev('workspace_prepared', null, payload))).toEqual({ text, tone: tone as 'mark' })
  }
})

test("taking the sandbox's work back reads as what the node's copy missed", () => {
  const error = 'taking the trees back took longer than 120s'
  const lines: [Record<string, unknown>, string, string][] = [
    [{ outcome: 'timed_out', why: 'during a turn', error, failures: 1, ms: 120_000 }, `work not taken back · during a turn · ${error} · the node keeps its last copy`, 'crit'],
    [{ outcome: 'failed', why: 'exit', error: 'the sandbox is gone', failures: 3 }, 'the sandbox ended with changes the node may not have · the sandbox is gone · 3 failures in a row', 'crit'],
    [{ outcome: 'ok', why: 'turn end', recovered: 2, files: 12, bytes: 48_200, ms: 2_000 }, 'work taken back again · after 2 failed syncs · turn end · 12 files, 48 KB · 2s', 'ok'],
    [{ outcome: 'ok', why: 'exit', files: 12, bytes: 48_200, ms: 2_000 }, 'work taken back as the sandbox ended · 12 files, 48 KB · 2s', 'mark'],
  ]
  for (const [payload, text, tone] of lines) {
    expect(eventLine(ev('workspace_sync', null, payload))).toEqual({ text, tone: tone as 'crit' })
  }
})

test('a queued message says where it went, or that it is still waiting', () => {
  const at = (kind: string, payload: Record<string, unknown>, at_ms: number) => ({ ...ev(kind, null, payload), at_ms })
  const events = [
    at('prompt_queued', { message_id: 'm1', text: 'use staging' }, 1),
    at('prompt_queued', { message_id: 'm2', text: 'rerun it' }, 2),
    at('prompt_queued', { message_id: 'm3', text: 'and say so' }, 3),
    at('prompt_delivered', { message_ids: ['m1'], tool: 'review_status' }, 4),
    at('user_prompt', { text: 'rerun it', queued: ['m2'] }, 5),
  ]
  const delivered = queuedDeliveries(events)
  expect(delivered.get('m1')).toEqual({ via: 'tool', tool: 'review_status', at_ms: 4 })
  expect(delivered.get('m2')).toEqual({ via: 'prompt', at_ms: 5 })
  expect(delivered.has('m3')).toBe(false)
  expect(queuedStatus(delivered.get('m1'), false, '14:02')).toBe('delivered · in the review_status result · 14:02')
  expect(queuedStatus(delivered.get('m2'), false)).toBe('delivered · as the next prompt')
  expect(queuedStatus(undefined, false)).toBe(
    'queued · reaches the agent by the end of this turn',
  )
  expect(queuedStatus(undefined, true)).toBe('queued · never delivered: the session ended first')
  expect(eventLine(events[3])?.text).toBe('your queued message reached the agent · in the review_status result')
  expect(eventLine(ev('prompt_delivered', null, { message_ids: ['a', 'b'], tool: 'run_wait' }))?.text).toBe(
    'your 2 queued messages reached the agent · in the run_wait result',
  )
})

test('a harness restart says what became of the session', () => {
  const restored = eventLine(ev('harness_restarted', null, { outcome: 'restored', exit_code: 137, interrupted_turn: true }))
  expect(restored?.text).toBe('the harness stopped (exit 137) · restarted on this session; the cut turn carries on')
  const refused = eventLine(ev('harness_restarted', null, { outcome: 'refused', reason: 'the harness died again after 3 restarts; the session ends' }))
  expect(refused?.tone).toBe('crit')
  expect(refused?.text).toContain('after 3 restarts')
})

test('a compaction says how much smaller the context got and what went', () => {
  const summarised = eventLine(
    ev('context_compacted', null, { trigger: 'threshold', tokens_before: 49_800, tokens_after: 6_200, summarised_messages: 34, pruned_results: 0, summary: 'did things' }),
  )
  expect(summarised?.tone).toBe('sys')
  expect(summarised?.text).toBe(`context compacted · ~${formatTokens(49_800)} → ~${formatTokens(6_200)} tokens · 34 earlier messages summarised`)
  const pruned = eventLine(ev('context_compacted', null, { trigger: 'overflow', tokens_before: 70_000, tokens_after: 40_000, summarised_messages: 0, pruned_results: 1 }))
  expect(pruned?.text).toContain('after the model refused it as too long')
  expect(pruned?.text).toContain('1 old tool output cut')
})

test('a compaction the operator asked for says so', () => {
  const manual = eventLine(ev('context_compacted', null, { trigger: 'manual', tokens_before: 48_000, tokens_after: 3_100, summary: 'the ledger is half done' }))
  expect(manual?.text).toBe(`context compacted on request · ~${formatTokens(48_000)} → ~${formatTokens(3_100)} tokens`)
})

test('a compaction shows as running until it is done or its turn ends', () => {
  const started = ev('context_compacting', null, { trigger: 'manual' })
  expect(eventLine(started)).toEqual({ text: 'compacting the conversation… · on request', tone: 'wait' })
  expect(eventLine(ev('context_compacting', null, {}))?.text).toBe('compacting the conversation…')
  const leaves = (events: Event[]) => groupLog(events).map((l) => l.event?.kind)
  expect(leaves([ev('user_prompt'), started])).toEqual(['user_prompt', 'context_compacting'])
  expect(leaves([started, ev('context_compacted', null, { trigger: 'manual' }), ev('turn_end')])).toEqual(['context_compacted', 'turn_end'])
  // One whose summary could not be had ends with its turn.
  expect(leaves([ev('context_compacting', null, { trigger: 'threshold' }), ev('turn_end')])).toEqual(['turn_end'])
})

test('asking an ended session again says it is the same conversation, or why it is not', () => {
  const resumed = eventLine(ev('conversation_resumed', null, { outcome: 'resumed', from_state: 'closed', end_reason: 'killed_user' }))
  expect(resumed?.text).toBe('asked again after it ended · in its own conversation')
  const compacting = eventLine(ev('conversation_resumed', null, { outcome: 'resumed', from_state: 'suspended', compact: true }))
  expect(compacting?.text).toBe('asked again after it was suspended · compacting its conversation first')
  const gone = eventLine(
    ev('conversation_resumed', null, { outcome: 'failed', gone: true, from_state: 'closed', reason: 'the claude harness no longer has a record of conversation c1' }),
  )
  expect(gone?.tone).toBe('crit')
  expect(gone?.text).toBe('its conversation cannot be restored · the claude harness no longer has a record of conversation c1 · left as it ended')
})

test('the node carrying a session on says whether it kept its conversation', () => {
  const resumed = eventLine(ev('conversation_resumed', null, { outcome: 'resumed', from_state: 'suspended', by_node: true }))
  expect(resumed?.text).toBe('carried on after it was suspended · in its own conversation')
  expect(eventLine(ev('carried_on', null, { how: 'in_place', kind: 'held' }))?.text).toBe('carried on in its own conversation')
  const fell = eventLine(ev('carried_on', null, { how: 'new_session', kind: 'interrupted', reason: 'its harness never started a conversation' }))
  expect(fell?.tone).toBe('wait')
  expect(fell?.text).toBe('carried on in a new session · its harness never started a conversation')
})

test("a subagent's calls and asks sit under the spawn, not in the parent's run", () => {
  const log = groupLog([
    ev('tool_call', 'c1', { title: 'subagent: look', kind: 'think' }),
    ev('policy_allowed', null, { kind: 'think', tool_call_id: 'c1' }),
    ev('tool_call', 'c1/a', { title: '[look] read src/lib.rs', parent: 'c1' }),
    ev('policy_allowed', null, { kind: 'read', tool_call_id: 'c1/a', parent: 'c1' }),
    ev('tool_call', 'c1/b', { title: '[look] shell cargo test', parent: 'c1' }),
    ev('permission_request', 'p1', { title: '[look] shell cargo test', tool_call_id: 'c1/b', parent: 'c1' }),
    ev('tool_result', 'c1/a', { status: 'completed', output: 'fn main() {}' }),
    ev('tool_call', 'c2', { title: 'read README.md', kind: 'read' }),
    ev('tool_result', 'c2', { status: 'completed' }),
  ])
  // One run: the child's ask did not break the parent's calls apart.
  expect(log.map((e) => e.kind)).toEqual(['tools'])
  const [spawn, read] = log[0].tools!
  expect(spawn.call.ref_id).toBe('c1')
  expect(spawn.kind).toBe('think')
  expect(read.call.ref_id).toBe('c2')
  const children = spawn.children!
  expect(children.map((e) => e.kind)).toEqual(['tools', 'leaf'])
  expect(children[0].tools!.map((t) => [t.call.ref_id, t.result?.payload.status, t.kind])).toEqual([
    ['c1/a', 'completed', 'read'],
    ['c1/b', undefined, undefined],
  ])
  expect(children[1].event!.kind).toBe('permission_request')
})

test('a turn header says what it spent, and a compaction the harness counted nothing of says what the gateway saw', () => {
  const end = (payload: Record<string, unknown>) => ({ ...ev('turn_end', null, payload), at_ms: 5_000 })
  const chips = (payload: Record<string, unknown>) => turnChips(turnSummary(end(payload), 1_000, null, null))
  expect(chips({ stop_reason: 'end_turn', usage: { total_tokens: 1_200 } })).toEqual(['4.0s', `${formatTokens(1_200)} in`])
  expect(chips({ stop_reason: 'end_turn', compact: true, usage_unreported: true, charged_tokens: 166_933 })).toEqual([
    '4.0s',
    `${formatTokens(166_933)} in`,
    'compacted',
  ])
  expect(chips({ stop_reason: 'end_turn', compact: true, usage_unreported: true })).toEqual(['4.0s', 'compacted'])
  expect(chips({ stop_reason: 'nothing_to_compact', compact: true, usage: { total_tokens: 0 } })).toEqual(['4.0s', '0 in', 'nothing to compact'])
  expect(chips({ stop_reason: 'max_turn_requests', usage: { total_tokens: 900 } })).toEqual([
    '4.0s',
    `${formatTokens(900)} in`,
    "stopped at the harness's request limit · a prompt carries on",
  ])
})

test('a saved context says what was saved and before what, or that it was not', () => {
  const compaction = eventLine(
    ev('context_saved', null, { index: 1, before: 'compaction', trigger: 'manual', transcript_files: 1, scratchpad_files: 2 }),
  )
  expect(compaction).toEqual({
    text: "full conversation saved before compacting · with the harness's transcript and 2 scratchpad files",
    tone: 'sys',
  })
  const restart = eventLine(ev('context_saved', null, { index: 2, before: 'restart', transcript_files: 0, scratchpad_files: 0 }))
  expect(restart?.text).toBe('full conversation saved before the harness restarted · with an empty scratchpad')
  const failed = eventLine(ev('context_saved', null, { before: 'compaction', error: 'disk full' }))
  expect(failed).toEqual({ text: 'could not save the conversation before compacting · disk full', tone: 'crit' })
  // It is a line of its own, beside the compaction it was taken for.
  const leaves = (events: Event[]) => groupLog(events).map((l) => l.event?.kind)
  expect(
    leaves([
      ev('context_compacting', null, { trigger: 'manual' }),
      ev('context_saved', null, { index: 1, before: 'compaction' }),
      ev('context_compacted', null, { trigger: 'manual' }),
    ]),
  ).toEqual(['context_saved', 'context_compacted'])
})

test('a fetch from the read-only origin names what it brought', () => {
  expect(
    gitFetchLine({
      repository: 'o/r',
      protocol: 'v2',
      fetched: [
        { sha: '1111111111111111111111111111111111111111', refs: ['HEAD', 'refs/heads/main'] },
        { sha: '2222222222222222222222222222222222222222', refs: [] },
      ],
    }),
  ).toBe('git fetch from origin · o/r · main 111111111111 · 222222222222')
  expect(gitFetchLine({})).toBe('git fetch from origin · origin')
})
