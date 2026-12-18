import { expect, test } from 'bun:test'
import {
  atOnce,
  defaultRuntime,
  limitKey,
  limitsLine,
  nodeFit,
  nodeLimits,
  shortOf,
  destinations,
  learnRuntimes,
  memorySize,
  outOfMemory,
  roomierRuntimes,
  parseDestination,
  retiredRuntime,
  runsOnLabel,
  runtimeAbout,
  runtimeName,
  runtimeChoiceText,
  runtimeVisible,
  sessionRunsOn,
  sessionRunsOnDetail,
} from './runtimes'
import type { KnownRuntime, NodeInfo, OfferedRuntime } from './types'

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

const podman: OfferedRuntime = {
  runtime: 'podman',
  tier: 'container',
  default: true,
}
const vm: OfferedRuntime = {
  runtime: 'apple',
  tier: 'microvm',
  default: false,
}
const laptop = node({
  id: 'l',
  name: 'laptop',
  is_self: true,
  runtimes: [podman, vm],
})
const home = node({
  id: 'h',
  name: 'home',
  runtimes: [
    { ...podman, default: false },
    { ...vm, default: true },
  ],
})
const old = node({ id: 'o', name: 'old' })

// What this node's build carries, as its own row says.
const KNOWN: KnownRuntime[] = [
  { runtime: 'podman', title: 'podman', about: 'Rootless Podman.', tier: 'container' },
  { runtime: 'apple', title: 'Apple container', about: 'A VM each.', tier: 'microvm' },
  { runtime: 'kubernetes', title: 'Kubernetes pod', about: 'A pod each.', tier: 'container' },
]
learnRuntimes([node({ id: 'self', is_self: true, known_runtimes: KNOWN })])

test('a runtime this build carries is named as its driver names it', () => {
  expect(runtimeName('podman')).toBe('podman')
  expect(runtimeName('kubernetes')).toBe('Kubernetes pod')
  expect(runtimeAbout('apple')).toBe('A VM each.')
})

test("a peer's runtime this build has never heard of is named as the peer's row names it", () => {
  const sprites: OfferedRuntime = { runtime: 'sprites', tier: 'microvm', default: true, title: 'Fly Sprites', about: 'A Fly Machine each.' }
  const fly = node({ id: 'f', name: 'fly', runtimes: [sprites] })
  learnRuntimes([node({ id: 'self', is_self: true, known_runtimes: KNOWN }), fly])
  expect(runsOnLabel('sprites', false)).toBe('runs there · Fly Sprites')
  expect(sessionRunsOnDetail({ node_id: 'f', runs_on: 'sprites', runs_on_tier: 'microvm' }, [fly])).toBe('runs there · Fly Sprites · microVM')
  expect(runtimeAbout('sprites')).toBe('A Fly Machine each.')
  // A frame that carries less forgets nothing learnt.
  learnRuntimes([fly, node({ id: 'self', is_self: true })])
  expect(runtimeName('sprites')).toBe('Fly Sprites')
})

test("this build's own name for a runtime wins over a peer's", () => {
  learnRuntimes([node({ id: 'p', name: 'p', runtimes: [{ runtime: 'apple', tier: 'microvm', default: true, title: 'Apple VM' }] })])
  expect(runtimeName('apple')).toBe('Apple container')
})

test('a runtime no row names reads as its name', () => {
  expect(runtimeName('somewhere-new')).toBe('somewhere-new')
  expect(runtimeAbout('somewhere-new')).toBeNull()
  expect(runsOnLabel('somewhere-new', true)).toBe('runs here · somewhere-new')
})

test('only stored history names a retired runtime, which keeps its old words', () => {
  expect(retiredRuntime('digitalocean')).toEqual({ name: 'DigitalOcean', label: 'DigitalOcean sandbox' })
  expect(retiredRuntime('podman')).toBeNull()
  expect(retiredRuntime('constructor')).toBeNull()
  expect(runtimeName('digitalocean')).toBe('DigitalOcean sandbox')
})

test('runs-on says here or there, and names an older node’s DigitalOcean sandbox as it was', () => {
  expect(runsOnLabel('podman', true)).toBe('runs here · podman')
  expect(runsOnLabel('apple', false)).toBe('runs there · Apple container')
  expect(runsOnLabel('digitalocean', true)).toBe('DigitalOcean sandbox')
})

test("a session's chip names where it executes, with the tier in the detail", () => {
  const nodes = [laptop, home]
  expect(sessionRunsOn({ node_id: 'h', runs_on: 'apple' }, nodes)).toBe('runs there · Apple container')
  expect(sessionRunsOn({ node_id: 'l', runs_on: 'podman' }, nodes)).toBe('runs here · podman')
  expect(sessionRunsOn({ node_id: 'h', runs_on: null }, nodes)).toBeNull()
  expect(sessionRunsOnDetail({ node_id: 'h', runs_on: 'apple', runs_on_tier: 'microvm' }, nodes)).toBe(
    'runs there · Apple container · microVM',
  )
  expect(sessionRunsOnDetail({ node_id: 'h', runs_on: 'digitalocean', runs_on_tier: 'microvm' }, nodes)).toBe(
    'DigitalOcean sandbox · microVM',
  )
})

test('the default is what the node says it picks now', () => {
  expect(defaultRuntime(home)?.runtime).toBe('apple')
  expect(defaultRuntime(old)).toBeNull()
  expect(runtimeChoiceText(home, '')).toBe('runs there · Apple container')
  expect(runtimeChoiceText(laptop, '')).toBe('runs here · podman')
  expect(runtimeChoiceText(laptop, 'apple')).toBe('runs here · Apple container')
  expect(runtimeChoiceText(old, '')).toBe('node decides')
})

test('runs on shows for a choice, or beside a shown node segment', () => {
  expect(runtimeVisible(laptop, false)).toBe(true)
  expect(runtimeVisible(node({ runtimes: [podman] }), false)).toBe(false)
  expect(runtimeVisible(node({ runtimes: [podman] }), true)).toBe(true)
  expect(runtimeVisible(old, true)).toBe(false)
})

test('an out-of-memory end offers the other runtimes, roomiest first', () => {
  expect(
    outOfMemory("the harness process died mid-turn: killed: out of memory at 2 GB on home's Kubernetes runtime"),
  ).toBe(true)
  expect(outOfMemory('killed by SIGKILL (exit 137)')).toBe(false)
  expect(memorySize(2 ** 31)).toBe('2 GB')
  expect(memorySize(3 * 2 ** 29)).toBe('1.5 GB')
  const n = node({
    is_self: false,
    runtimes: [
      { runtime: 'kubernetes', tier: 'container', default: true, memory_bytes: 2 ** 31 },
      { runtime: 'apple', tier: 'microvm', default: false, memory_bytes: 2 ** 33 },
    ],
  })
  expect(roomierRuntimes(n, 'kubernetes')).toEqual([{ runtime: 'apple', label: 'runs there · Apple container · 8 GB' }])
})

test('destinations list node and runtime together', () => {
  const list = destinations([laptop, old])
  expect(list.map((d) => d.label)).toEqual([
    'this node · let it decide (now runs here · podman)',
    'this node · runs here · podman',
    'this node · runs here · Apple container',
    'old',
  ])
  expect(parseDestination(list[2].value)).toEqual({
    nodeId: 'l',
    runtime: 'apple',
  })
  expect(parseDestination('o|')).toEqual({ nodeId: 'o', runtime: '' })
})

const GB = 2 ** 30
const pod: OfferedRuntime = { runtime: 'kubernetes', tier: 'container', default: true, cpu: 1, memory_bytes: 2 * GB, disk_bytes: 10 * GB, max_sessions: 2, limits: true }
const roomy: OfferedRuntime = { runtime: 'apple', tier: 'microvm', default: false, cpu: 4, memory_bytes: 8 * GB, max_sessions: 6, limits: true }

test('a runtime says what a session gets there, and an older one that it does not know', () => {
  expect(limitsLine(pod)).toBe('1 CPU · 2 GB · 10 GB disk')
  expect(limitsLine(roomy)).toBe('4 CPU · 8 GB')
  expect(limitsLine({ ...podman, limits: true })).toBe('no limits of its own')
  expect(limitsLine(podman)).toBe('limits unknown')
  expect(atOnce(pod)).toBe('2 at once')
  expect(atOnce(podman)).toBeNull()
  expect(nodeLimits(node({ runtimes: [pod, roomy] }))).toBe('1 CPU · 2 GB · 10 GB disk · 2 at once')
  expect(nodeLimits(node({}))).toBe('limits unknown')
  expect(limitKey('kubernetes', 'memory')).toBe('runtime.kubernetes.memory')
  expect(limitKey('apple', 'cpu')).toBe('runtime.apple.cpu')
})

test('a runtime short of what the repository needs says so with its key; a roomier one fits', () => {
  const needs = { memory_bytes: 6 * GB, cpu: null }
  expect(shortOf(pod, needs, 'home', 'orbit')).toBe('orbit needs 6 GB; a session on home gets 2 GB (runtime.kubernetes.memory)')
  expect(shortOf(roomy, needs, 'home', 'orbit')).toBeNull()
  expect(shortOf(podman, needs, 'home', 'orbit')).toBeNull()
  expect(shortOf(pod, null, 'home', 'orbit')).toBeNull()
  expect(shortOf(pod, { memory_bytes: null, cpu: 2 }, 'home', 'orbit')).toBe('orbit needs 2 CPU; a session on home gets 1 (runtime.kubernetes.cpu)')

  const home = node({ name: 'home', runtimes: [pod, roomy] })
  const fit = nodeFit(home, needs, 'orbit')
  expect(fit.redirect?.runtime).toBe('apple')
  expect(fit.blocked).toBeNull()
  expect(nodeFit(node({ name: 'home', runtimes: [pod] }), needs, 'orbit').blocked).toContain('needs 6 GB')
  expect(nodeFit(home, { memory_bytes: GB, cpu: null }, 'orbit')).toEqual({ redirect: null, blocked: null, why: null })
})
