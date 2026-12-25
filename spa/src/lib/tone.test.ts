import { expect, test } from 'bun:test'
import { meterShare, sessionIcon, sessionLabel, sessionTone } from './tone'
import { ICON } from './icons'
import type { Session } from './types'

test('an ended session is green only when its work landed', () => {
  expect(sessionTone({ state: 'closed', end_reason: 'phase_done' })).toBe('ok')
  expect(sessionTone({ state: 'closed', end_reason: 'item_close' })).toBe('ok')
  expect(sessionTone({ state: 'closed', end_reason: 'change_landed' })).toBe('ok')
  expect(sessionTone({ state: 'closed', end_reason: 'merged' })).toBe('ok')
  expect(sessionTone({ state: 'closed', end_reason: null })).toBe('ok')
})

test('an ended session that neither failed nor finished is quiet', () => {
  for (const end_reason of ['killed_user', 'detached', 'continued', 'node_restart', 'provider_exhausted']) {
    expect(sessionTone({ state: 'closed', end_reason })).toBe('dim')
  }
})

test('failure is red whether the state or the end reason says so', () => {
  expect(sessionTone({ state: 'failed', end_reason: null })).toBe('crit')
  expect(sessionTone({ state: 'killed_budget', end_reason: 'budget' })).toBe('crit')
  expect(sessionTone({ state: 'closed', end_reason: 'error' })).toBe('crit')
  expect(sessionTone({ state: 'closed', end_reason: 'incompatible' })).toBe('crit')
  expect(sessionTone({ state: 'closed', end_reason: 'harness_died' })).toBe('crit')
})

test('a live session is waiting on you or running', () => {
  expect(sessionTone({ state: 'waiting_on_you', end_reason: null })).toBe('wait')
  expect(sessionTone({ state: 'paused', end_reason: null })).toBe('wait')
  expect(sessionTone({ state: 'running', end_reason: null })).toBe('run')
  expect(sessionTone({ state: 'suspended', end_reason: null })).toBe('run')
})

test('each session state has its gutter icon', () => {
  const at = (state: Session['state'], end_reason: Session['end_reason'] = null, phase = 'execute') =>
    sessionIcon({ state, end_reason, phase } as Pick<Session, 'state' | 'end_reason' | 'phase'>)
  expect(at('waiting_on_you')).toBe(ICON.waiting)
  expect(at('running')).toBe(ICON.ring_or_spinner)
  expect(at('starting')).toBe(ICON.ring_or_spinner)
  expect(at('closed', 'phase_done')).toBe(ICON.merged)
  expect(at('closed', 'phase_done', 'plan')).toBe(ICON.plan_update)
  expect(at('closed', 'item_close')).toBe(ICON.closed)
  expect(at('closed', 'merged')).toBe(ICON.merged)
  expect(at('closed', 'harness_died')).toBe(ICON.failed)
  expect(at('failed')).toBe(ICON.failed)
})

test('the meter is the share of the budget spent, capped, and absent with no budget', () => {
  expect(meterShare(412_000, 2_000_000)).toBe(21)
  expect(meterShare(3_000_000, 2_000_000)).toBe(100)
  expect(meterShare(5, 0)).toBeNull()
})

test('a session whose sandbox is put away says so after its state', () => {
  const session = (state: Session['state'], sandbox_paused_ms: number | null) =>
    ({ state, end_reason: null, harness_id: 'claude', sandbox_paused_ms }) as unknown as Session
  expect(sessionLabel(session('waiting_on_you', 1_789_000_000_000))).toBe('Waiting on you · sandbox paused')
  expect(sessionLabel(session('running', 1_789_000_000_000))).toBe('Running · sandbox paused')
  expect(sessionLabel(session('running', null))).toBe('Running')
})
