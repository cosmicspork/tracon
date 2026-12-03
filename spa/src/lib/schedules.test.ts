import { expect, test } from 'bun:test'
import {
  byNode,
  cliForm,
  nextUp,
  ruleOf,
  runChip,
  untilLabel,
  whenLabel,
  whenOf,
  defaultWhen,
  ruleWords,
} from './schedules'
import type { Schedule, ScheduleRun } from './types'

const NOW = Date.parse('2026-12-03T10:00:00Z')

function schedule(over: Partial<Schedule> = {}): Schedule {
  return {
    id: 's1',
    node_id: 'n-home',
    node_name: 'home',
    channel: 'personal',
    name: 'Triage advisories',
    start: { prompt: 'Check new advisories', repo_path: 'github.com/acme/orbit' },
    rule: { kind: 'every', unit: 'day', at: '06:00', tz: 'Europe/Amsterdam' },
    describe: 'every day at 06:00 (Europe/Amsterdam)',
    overlap: 'skip',
    pause_after: null,
    paused: null,
    next_due_ms: NOW + 2 * 3_600_000,
    failures_in_a_row: 0,
    created_ms: 0,
    updated_ms: 0,
    runs: [],
    here: true,
    ...over,
  }
}

function run(outcome: ScheduleRun['outcome'], over: Partial<ScheduleRun> = {}): ScheduleRun {
  return {
    id: 'r',
    schedule_id: 's1',
    due_ms: NOW - 3_600_000,
    fired_ms: NOW - 3_600_000,
    manual: false,
    session_id: null,
    work_item_id: null,
    outcome,
    detail: null,
    ended_ms: null,
    ...over,
  }
}

test('a next time reads as how soon it comes', () => {
  expect(untilLabel(NOW + 30_000, NOW)).toBe('now')
  expect(untilLabel(NOW + 5 * 60_000, NOW)).toBe('in 5m')
  expect(untilLabel(NOW + 2 * 3_600_000, NOW)).toBe('in 2h')
  // Two days on from a Thursday.
  expect(untilLabel(Date.parse('2026-12-05T12:00:00'), Date.parse('2026-12-03T12:00:00'))).toBe('Sat')
})

test('a run chip says how it went, and a failure why', () => {
  expect(runChip(run('succeeded'), NOW)).toMatchObject({ tone: 'ok', text: '1h ago · ended' })
  const failed = runChip(run('failed', { detail: 'channel is at its daily ceiling' }), NOW)
  expect(failed.tone).toBe('crit')
  expect(failed.title).toBe('channel is at its daily ceiling')
  expect(runChip(run('started', { manual: true }), NOW).text).toBe('1h ago · running · run by hand')
})

test('schedules group by the node that keeps them, this one first', () => {
  const groups = byNode([
    schedule({
      id: 'a',
      node_id: 'n-work',
      node_name: 'work-mac',
      here: false,
      unreachable: 'work-mac is unreachable',
    }),
    schedule({ id: 'b' }),
    schedule({ id: 'c', next_due_ms: NOW + 60_000 }),
  ])
  expect(groups.map((g) => g.name)).toEqual(['home', 'work-mac'])
  expect(groups[0].schedules.map((s) => s.id)).toEqual(['c', 'b'])
  expect(groups[1].unreachable).toBe('work-mac is unreachable')
})

test('the next runs leave out paused schedules', () => {
  const up = nextUp([
    schedule({ id: 'later', next_due_ms: NOW + 9e6 }),
    schedule({ id: 'paused', paused: { at_ms: NOW, reason: 'paused by the operator' }, next_due_ms: null }),
    schedule({ id: 'soon', next_due_ms: NOW + 1e5 }),
  ])
  expect(up.map((s) => s.id)).toEqual(['soon', 'later'])
})

test('the command line makes the same schedule', () => {
  expect(
    cliForm(
      schedule({
        start: { prompt: 'Check "new" advisories', repo_path: 'github.com/acme/orbit', budget_tokens: 500000 },
      }),
      'home',
    ),
  ).toBe(
    'tracon schedule add --node home --repo github.com/acme/orbit --every day --at 06:00 --tz Europe/Amsterdam --budget 500000 "Check \\"new\\" advisories"',
  )
})

test('the when form gives a rule, or says what is missing', () => {
  const f = {
    ...defaultWhen(),
    mode: 'repeat' as const,
    unit: 'week' as const,
    at: '18:00',
    on: 'sun' as const,
    tz: 'UTC',
  }
  expect(ruleOf(f)).toEqual({ kind: 'every', unit: 'week', at: '18:00', tz: 'UTC', on: 'sun' })
  expect(whenLabel(f)).toBe('every Sunday at 18:00')
  expect(ruleOf({ ...f, unit: 'day', at: '9am' })).toBe('give a time of day, HH:MM')
  expect(ruleOf({ ...f, unit: 'hour', at: ':15' })).toEqual({ kind: 'every', unit: 'hour', at: '15', tz: 'UTC' })
  expect(ruleOf({ ...f, mode: 'once', once: '' })).toBe('say when: a date and time')
  expect(whenLabel(defaultWhen())).toBe('now')
  // Round trip through a stored rule.
  expect(ruleOf(whenOf({ kind: 'every', unit: 'weekday', at: '07:30', tz: 'UTC' }, 'start'))).toEqual({
    kind: 'every',
    unit: 'weekday',
    at: '07:30',
    tz: 'UTC',
  })
})

test('the rule drops the zone when it is the viewer’s', () => {
  expect(ruleWords(schedule(), 'Europe/Amsterdam')).toBe('every day at 06:00')
  expect(ruleWords(schedule(), 'UTC')).toBe('every day at 06:00 (Europe/Amsterdam)')
})
