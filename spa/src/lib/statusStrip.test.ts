import { expect, test } from 'bun:test'
import { statusLines, type StripInput } from './statusStrip'

const calm: StripInput = {
  connectionLost: false,
  node: { state: 'ready' },
  cannotRun: null,
  stale: null,
  restart: null,
  hubDown: false,
  reconnected: null,
}

test('nothing wrong, nothing shown', () => {
  expect(statusLines(calm)).toEqual([])
})

test('every condition at once: red first, then the accent, then grey', () => {
  const lines = statusLines({
    ...calm,
    hubDown: true,
    stale: { running: '0.30.0', page: '0.29.0' },
    node: { state: 'refused', failed_check: 'runtime', failed_detail: 'podman: no socket' },
    connectionLost: true,
    signIns: [{ provider: 'Anthropic', nodes: ['laptop'], href: '/settings#connections' }],
    policy: { shipped: 4, running: 3 },
  })
  expect(lines.map((l) => [l.key, l.tone])).toEqual([
    ['connection', 'crit'],
    ['refused', 'crit'],
    ['stale', 'info'],
    ['hub', 'dim'],
    ['sign-in:Anthropic', 'dim'],
    ['policy', 'dim'],
  ])
  // Technical details are folded on the refused line, remedy included.
  expect(lines[1].details?.map(([k]) => k)).toEqual(['check', 'saw', 'remedy'])
})

test('amber is never a status colour', () => {
  const lines = statusLines({
    ...calm,
    stale: { running: '1', page: '0' },
    restart: { tone: 'warn', headline: 'Restarting when idle', detail: 'about to restart', offer: false, withdraw: true },
    reconnected: 3,
  })
  expect(lines.map((l) => l.tone)).toEqual(['info', 'info', 'ok'])
  expect(lines[1].action).toEqual({ kind: 'restart' })
  expect(lines[2].detail).toBe('3 queued updates handed to the hub')
})

test('a restart that would fail is red; the runtime setting up is grey', () => {
  const lines = statusLines({
    ...calm,
    node: { state: 'refused', reconciling: true },
    restart: { tone: 'crit', headline: 'node.toml does not load', detail: 'fix it', offer: false, withdraw: false },
  })
  expect(lines.map((l) => [l.key, l.tone])).toEqual([
    ['restart', 'crit'],
    ['reconciling', 'dim'],
  ])
  expect(lines[0].action).toBeUndefined()
})
