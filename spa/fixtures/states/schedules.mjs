// Schedules (/schedules): grouped by the node that keeps each one, a peer's
// as it last reported them, a paused one with its reason, the editor, and the
// empty page. Shapes follow node/src/schedule.rs `view` and
// node/src/http/schedules.rs `reported`.

const area = 'schedules'

const SELF = '9f31c6a870d24b5e8c1f0a6d3e7b2905a4c8d1e6f0b3a7c2d5e8f1a4b7c0d3e6'
const PEER = '4b8e2d90c1f6a35720e9d4b8a1c5f3e7d0b6a2c8e4f1d7b3a9c5e0f2d8b4a6c1'

const run = (id, schedule_id, o = {}) => ({
  id,
  schedule_id,
  due_ms: -86400000,
  fired_ms: -86400000,
  manual: false,
  session_id: null,
  work_item_id: null,
  outcome: 'succeeded',
  detail: null,
  ended_ms: -85000000,
  ...o,
})

const schedule = (id, o = {}) => ({
  id,
  node_id: SELF,
  node_name: 'laptop',
  channel: 'personal',
  name: 'Nightly dependency bump',
  start: {
    prompt: 'Bump the dependencies that have patch releases and run the checks.',
    repo_path: '/home/me/src/orbit',
  },
  rule: { kind: 'every', unit: 'weekday', at: '09:00', tz: 'Asia/Kolkata' },
  describe: 'every weekday at 09:00 (Asia/Kolkata)',
  overlap: 'skip',
  pause_after: 3,
  paused: null,
  next_due_ms: 5400000,
  failures_in_a_row: 0,
  created_ms: -900000000,
  updated_ms: -900000000,
  runs: [],
  here: true,
  ...o,
})

const NIGHTLY = schedule('sch-nightly', {
  runs: [
    run('run-3', 'sch-nightly', { session_id: 'c1d2e3f4-0000-4000-8000-000000000003', due_ms: -86400000 }),
    run('run-2', 'sch-nightly', {
      outcome: 'skipped',
      detail: 'the last run is still going',
      due_ms: -172800000,
      ended_ms: -172800000,
    }),
    run('run-1', 'sch-nightly', {
      outcome: 'failed',
      detail: 'the repo has no branch main',
      due_ms: -259200000,
      ended_ms: -259100000,
    }),
  ],
})
const WEEKLY = schedule('sch-weekly', {
  name: 'Weekly flaky-test sweep',
  start: {
    prompt: 'Find the tests that failed and passed on retry this week and fix one.',
    repo_path: '/home/me/src/orbit',
    phase: 'plan',
  },
  rule: { kind: 'every', unit: 'week', at: '18:30', tz: 'Asia/Kolkata', on: 'fri' },
  describe: 'every Fri at 18:30 (Asia/Kolkata)',
  next_due_ms: 259200000,
})
const PAUSED = schedule('sch-paused', {
  name: 'Release notes draft',
  rule: { kind: 'once', at_ms: -3600000 },
  describe: null,
  paused: { at_ms: -3500000, reason: 'paused after 3 failed runs in a row' },
  failures_in_a_row: 3,
  next_due_ms: null,
})
const PEERS = schedule('sch-peer', {
  node_id: PEER,
  node_name: 'work-pod',
  channel: 'work',
  name: 'Hourly queue metrics',
  rule: { kind: 'every', unit: 'hour', at: '15', tz: 'UTC' },
  describe: 'every hour at :15 (UTC)',
  next_due_ms: 1200000,
  here: false,
  reported_ms: -60000,
  unreachable: null,
})
const LOST = {
  ...PEERS,
  id: 'sch-lost',
  name: 'Nightly backup check',
  reported_ms: -2400000,
  unreachable: 'work-pod is not reachable',
}

const list = (schedules) => ({ node_id: SELF, schedules })

export default [
  {
    id: 'schedules-list',
    area,
    route: '/schedules',
    title: 'Schedules on this node and a peer',
    since: '#1283',
    note: "Grouped by node, this node first. Run chips, latest first: succeeded, skipped, failed. A paused once with its reason and Resume; a peer's row that can still be changed.",
    api: { 'GET /api/schedules': list([NIGHTLY, WEEKLY, PAUSED, PEERS]) },
  },
  {
    id: 'schedules-list-unreachable',
    area,
    route: '/schedules',
    title: 'A peer that keeps a schedule cannot be reached',
    note: 'Its rows dim and say what they need; their actions are off.',
    api: { 'GET /api/schedules': list([NIGHTLY, LOST]) },
  },
  {
    id: 'schedules-empty',
    area,
    route: '/schedules',
    title: 'No schedules yet',
    api: { 'GET /api/schedules': list([]) },
  },
  {
    id: 'schedules-new',
    area,
    route: '/schedules',
    title: 'The editor for a new schedule',
    note: 'With the command line that makes the same schedule.',
    api: { 'GET /api/schedules': list([NIGHTLY]) },
    act: async (page) => {
      await page.getByRole('button', { name: 'New schedule' }).first().click()
    },
  },
]
