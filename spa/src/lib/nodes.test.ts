import { generatedName } from './names'
import { expect, test } from 'bun:test'
import {
  eligibleNodes,
  harnessChoice,
  harnessFact,
  harnessTag,
  hubBanner,
  modelsForChannel,
  nodeHarnesses,
  nodeLabel,
  nodeReadiness,
  servingBanner,
  unreachableReason,
  cannotReach,
  outboxLine,
  staleReason,
  upsertNode,
} from './nodes'
import type { MeshState, NodeInfo } from './types'

function node(over: Partial<NodeInfo>): NodeInfo {
  return {
    id: 'x',
    name: 'x',
    state: 'ready',
    failed_check: null,
    failed_detail: null,
    harness: { id: 'omp', pinned: '1', found: '1', mismatch: false },
    models: [],
    checked_at_ms: null,
    is_self: false,
    reachable: true,
    last_seen_ms: null,
    ...over,
  }
}

const connected: MeshState = {
  hub: { state: 'connected' },
  hub_url: 'https://hub',
  node_id: 'me',
  fingerprint: null,
  last_ok_ms: null,
  queued: 0,
  delivered_since_reconnect: 0,
  undecryptable: 0,
  held: 0,
  last_error: null,
  last_refusal: null,
}

test('self sorts first, then by name; upsert replaces', () => {
  let list = upsertNode([], node({ id: 'z', name: 'zeta' }))
  list = upsertNode(list, node({ id: 'me', name: 'mine', is_self: true }))
  list = upsertNode(list, node({ id: 'a', name: 'alpha' }))
  expect(list.map((n) => n.id)).toEqual(['me', 'a', 'z'])
  list = upsertNode(list, node({ id: 'z', name: 'zeta', reachable: false }))
  expect(list.length).toBe(3)
  expect(list[2].reachable).toBe(false)
})

test('reasons follow hub and peer state', () => {
  const nodes = [node({ id: 'me', is_self: true }), node({ id: 'p', name: 'peer' }), node({ id: 'q', name: 'gone', reachable: false })]
  expect(unreachableReason(nodes, connected, 'me')).toBeNull()
  expect(unreachableReason(nodes, connected, 'p')).toBeNull()
  expect(unreachableReason(nodes, connected, 'q')).toBe('node unreachable')
  expect(unreachableReason(nodes, { ...connected, hub: { state: 'unreachable', since_ms: 1 } }, 'p')).toBe('hub unreachable')
  expect(unreachableReason(nodes, { ...connected, hub: { state: 'unreachable', since_ms: 1 } }, 'me')).toBeNull()
  expect(unreachableReason(nodes, connected, 'nope')).toBe('node unknown')
  expect(nodeLabel(nodes, 'p')).toBe('peer')
  expect(nodeLabel(nodes, 'abcdefghij')).toBe(generatedName('node', 'abcdefghij'))
})


test("a card's control names why its node cannot act, and this node's own never waits", () => {
  const nodes = [node({ id: 'me', is_self: true }), node({ id: 'p', name: 'peer' }), node({ id: 'q', name: 'gone', reachable: false })]
  expect(cannotReach(nodes, connected, '')).toBeNull()
  expect(cannotReach(nodes, connected, undefined)).toBeNull()
  expect(cannotReach(nodes, connected, 'me')).toBeNull()
  expect(cannotReach(nodes, connected, 'p')).toBeNull()
  expect(cannotReach(nodes, connected, 'q')).toBe('node unreachable')
})

test('channel models require a connected provider bound to that channel', () => {
  const providers = [
    {
      name: 'openai',
      state: 'connected' as const,
      kind: 'api_key' as const,
      can_login: false,
      identity: null,
      expires_ms: null,
      channels: ['work'],
      updated_ms: null,
    },
  ]
  const peer = node({ models: [{ value: 'm', name: 'm' }], providers })
  expect(modelsForChannel(peer, 'work')).toEqual(peer.models)
  expect(modelsForChannel(peer, 'personal')).toEqual([])
  expect(modelsForChannel(node({ is_self: true, models: peer.models }), 'work', providers)).toEqual(peer.models)
  expect(modelsForChannel(node({ models: peer.models, providers: [{ ...providers[0], state: 'disconnected' }] }), 'work')).toEqual([])
})

test('a provider signed in to two accounts offers each channel its own sign-in’s models', () => {
  const peer = node({
    models: [
      { value: 'codex/sol', name: 'Sol', channels: ['work'] },
      { value: 'codex/luna', name: 'Luna', channels: ['personal', 'work'] },
      // From an older build, or a provider with one sign-in: unrestricted.
      { value: 'codex/terra', name: 'Terra' },
    ],
    providers: [
      { name: 'codex', state: 'connected', kind: 'oauth', can_login: true, identity: null, expires_ms: null, channels: ['personal', 'work'], updated_ms: null },
    ],
  })
  expect(modelsForChannel(peer, 'personal').map((model) => model.value)).toEqual(['codex/luna', 'codex/terra'])
  expect(modelsForChannel(peer, 'work').map((model) => model.value)).toEqual(['codex/sol', 'codex/luna', 'codex/terra'])
})

test('a model cannot borrow another provider’s channel access', () => {
  const peer = node({
    models: [
      { value: 'openai/work-model', name: 'Work model' },
      { value: 'anthropic/personal-model', name: 'Personal model' },
    ],
    providers: [
      { name: 'openai', state: 'connected', kind: 'api_key', can_login: false, identity: null, expires_ms: null, channels: ['work'], updated_ms: null },
      { name: 'anthropic', state: 'connected', kind: 'api_key', can_login: false, identity: null, expires_ms: null, channels: ['personal'], updated_ms: null },
    ],
  })
  expect(modelsForChannel(peer, 'work').map((model) => model.value)).toEqual(['openai/work-model'])
  expect(modelsForChannel(peer, 'personal').map((model) => model.value)).toEqual(['anthropic/personal-model'])
  expect(modelsForChannel(peer, 'work', undefined, { providers: ['anthropic'] })).toEqual([])
  peer.providers![0].state = 'disconnected'
  expect(modelsForChannel(peer, 'work')).toEqual([])
})

test('legacy provider summaries cannot claim channel-scoped model access', () => {
  const peer = node({
    models: [{ value: 'anthropic/model', name: 'Model' }],
    providers: JSON.parse('[{"name":"anthropic","state":"connected"}]'),
  })
  expect(modelsForChannel(peer, 'work')).toEqual([])
})

test('eligible nodes respect membership and every readiness guard', () => {
  const nodes = [
    node({ id: 'me', is_self: true, models: [{ value: 'm', name: 'm' }] }),
    node({ id: 'p', models: [{ value: 'm', name: 'm' }] }),
    node({ id: 'r', state: 'refused', models: [{ value: 'm', name: 'm' }] }),
    node({ id: 'u', reachable: false, models: [{ value: 'm', name: 'm' }] }),
    node({ id: 'x', harness: { id: 'omp', pinned: '2', found: '1', mismatch: true }, models: [{ value: 'm', name: 'm' }] }),
    node({ id: 'empty' }),
  ]
  expect(eligibleNodes(nodes, {}, 'personal').map((n) => n.id)).toEqual(['me', 'p'])
  expect(eligibleNodes(nodes, { personal: ['p', 'u'] }, 'personal').map((n) => n.id)).toEqual(['p'])
  expect(hubBanner(connected)).toBeNull()
  expect(hubBanner({ ...connected, hub: { state: 'unreachable', since_ms: 1 } })).toBe('hub unreachable')
  expect(hubBanner(null)).toBeNull()
})

test('a node frame without loopback keeps the flag the request answered with', () => {
  let list = upsertNode([], node({ id: 'me', name: 'mine', is_self: true, loopback: true }))
  list = upsertNode(list, node({ id: 'me', name: 'mine', is_self: true, models: [{ value: 'm', name: 'm' }] }))
  expect(list[0].loopback).toBe(true)
  expect(list[0].models.length).toBe(1)
  // An answer that says otherwise is still believed.
  list = upsertNode(list, node({ id: 'me', name: 'mine', is_self: true, loopback: false }))
  expect(list[0].loopback).toBe(false)
})

test('a node frame from the stored row keeps whether the node is setting up its boundary', () => {
  let list = upsertNode([], node({ id: 'me', name: 'mine', is_self: true, state: 'refused', reconciling: true }))
  list = upsertNode(list, node({ id: 'me', name: 'mine', is_self: true, state: 'refused' }))
  expect(list[0].reconciling).toBe(true)
  list = upsertNode(list, node({ id: 'me', name: 'mine', is_self: true, state: 'ready', reconciling: false }))
  expect(list[0].reconciling).toBe(false)
})

test('an older node lists its one configured harness', () => {
  const [only] = nodeHarnesses(node({}))
  expect(only).toMatchObject({ id: 'omp', pinned: '1', default: true, image_state: 'unknown' })
})

test('a node is blocked only when every harness it runs is mismatched', () => {
  const models = [{ value: 'm', name: 'm' }]
  const native = { id: 'native', pinned: '1', found: '1', mismatch: false, default: true, image_state: 'current' as const }
  const claude = { id: 'claude', pinned: '2', found: '1', mismatch: true, default: false, image_state: 'stale' as const }
  expect(nodeReadiness(node({ models, harnesses: [native, claude] })).canRun).toBe(true)
  const both = [{ ...native, mismatch: true }, claude]
  expect(nodeReadiness(node({ models, harnesses: both })).label).toBe('Runtime mismatch')
})

test('only a model either harness runs offers a choice', () => {
  expect(harnessChoice({ value: 'anthropic/k', name: 'k', harnesses: ['native', 'claude'] })).toEqual(['native', 'claude'])
  expect(harnessChoice({ value: 'anthropic/s', name: 's', harnesses: ['claude'] })).toEqual([])
  expect(harnessChoice({ value: 'm', name: 'm' })).toEqual([])
  expect(harnessChoice(undefined)).toEqual([])
  expect(harnessTag({ value: 'a', name: 'a', harnesses: ['claude'] })).toBe('claude')
  expect(harnessTag({ value: 'b', name: 'b', harnesses: ['native', 'claude'] })).toBe('either')
  expect(harnessTag({ value: 'c', name: 'c' })).toBeNull()
})

test('a harness row shows what was found, never the pinned version in its place', () => {
  const h = { id: 'native', pinned: '1.4.2', default: false, image: null }
  expect(harnessFact({ ...h, found: '1.4.2', mismatch: false, image_state: 'current' })).toBe('native 1.4.2')
  expect(harnessFact({ ...h, found: '1.3.0', mismatch: true, image_state: 'stale' })).toBe('native 1.3.0 (expects 1.4.2)')
  expect(harnessFact({ ...h, found: null, mismatch: true, image_state: 'missing' })).toBe('native not installed')
  expect(harnessFact({ ...h, found: null, mismatch: false, image_state: 'unknown' })).toBe('native no version yet')
})

test('a serving node that cannot run says so, unless a ready peer runs instead', () => {
  const model = { value: 'anthropic/x', name: 'X' }
  const self = node({ id: 'me', is_self: true, models: [model] })
  expect(servingBanner([self])).toBeNull()
  expect(servingBanner([{ ...self, state: 'refused' }])).toBeNull()
  const mismatched = { ...self, harness: { id: 'claude', pinned: '2.5.0', found: '2.3.1', mismatch: true } }
  expect(servingBanner([mismatched])?.detail).toBe('it expects 2.5.0, but found 2.3.1.')
  expect(servingBanner([{ ...self, state: 'unknown' }])?.href).toBe('/settings#nodes')
  const bare = { ...self, models: [] }
  expect(servingBanner([bare])?.href).toBe('/settings#nodes')
  expect(servingBanner([bare, node({ id: 'p', models: [model] })])).toBeNull()
})

test('a node with local sessions off runs only while another of its runtimes is ready', () => {
  const model = { value: 'anthropic/x', name: 'X' }
  const off = node({ id: 'me', is_self: true, state: 'off', models: [model] })
  expect(nodeReadiness(off).label).toBe('Local sessions off')
  expect(nodeReadiness(off).canRun).toBe(false)
  const droplets = { runtime: 'digitalocean', tier: 'microvm', default: true, ready: true }
  expect(nodeReadiness({ ...off, runtimes: [droplets] }).canRun).toBe(true)
  // Not the isolation failure's banner, and none while a peer runs instead.
  expect(servingBanner([off])?.detail).toContain('off by configuration')
  expect(servingBanner([off, node({ id: 'p', models: [model] })])).toBeNull()
})

test("a peer behind on its outbox makes what is mirrored from it possibly stale", () => {
  const self = node({ id: 'me', is_self: true })
  const keeping = node({ id: 'up', is_self: false, outbox: { depth: 3, oldest_age_ms: 4_000, at_ms: 0, behind: false } })
  const behind = node({ id: 'mac', is_self: false, outbox: { depth: 41, oldest_age_ms: 881_000, at_ms: 0, behind: true } })
  const older = node({ id: 'old', is_self: false })
  const nodes = [self, keeping, behind, older]
  expect(staleReason(nodes, 'mac')).toBe('may be decided · 14m behind')
  expect(staleReason(nodes, 'up')).toBeNull()
  expect(staleReason(nodes, 'old')).toBeNull()
  expect(staleReason(nodes, 'me')).toBeNull()
  expect(staleReason(nodes, 'gone')).toBeNull()
  expect(staleReason(nodes, null)).toBeNull()
  expect(outboxLine(behind)).toBe('outbox 41 queued · oldest 14m')
  expect(outboxLine({ is_self: false, outbox: { depth: 0, oldest_age_ms: 0, at_ms: 0, behind: false } })).toBe('outbox empty')
  expect(outboxLine(older)).toBeNull()
  expect(outboxLine(self)).toBeNull()
})
