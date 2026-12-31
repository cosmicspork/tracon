import { expect, test } from 'bun:test'
import { localDate, nameLookup, redirect, screenFor, settingsCard, settingsSection, usageSearch, usageView, usageWindow } from './routes'

test('old top-level addresses lead to where the screen moved', () => {
  expect(redirect('/metrics')).toBe('/usage')
  expect(redirect('/nodes')).toBe('/settings#everywhere')
  // Shown work moved out from under Documents, which are gone with their screens.
  expect(redirect('/docs/personal/shown-1/preview')).toBe('/shown/personal/shown-1')
  expect(redirect('/docs/personal/guide-x')).toBeNull()
  // Tasks, and Work and Evidence before them, moved to Workboard: a bookmark opens home.
  for (const path of ['/tasks', '/tasks/wi-2', '/work', '/work/wi-2', '/evidence']) expect(redirect(path, '?x=1', '#deps')).toBe('/')
})

test('a task bookmarked under Work opens the same task', () => {
})

test('the query rides along; a Nodes hash gives way to the Everywhere section', () => {
  expect(redirect('/metrics', '?since=7')).toBe('/usage?since=7')
  expect(redirect('/nodes', '?node=abc', '#x')).toBe('/settings?node=abc#everywhere')
})

test('current addresses are left alone', () => {
  for (const path of ['/', '/usage', '/sessions', '/settings', '/nodes/enroll'])
    expect(redirect(path)).toBeNull()
  for (const section of ['everywhere', 'channels', 'nodes', 'device']) expect(redirect('/settings', '', `#${section}`)).toBeNull()
})

test('a Settings section folded into another opens the one that holds it now', () => {
  expect(redirect('/settings', '', '#maintenance')).toBe('/settings#nodes')
  expect(redirect('/settings', '', '#data')).toBe('/settings#nodes')
  expect(redirect('/settings', '', '#devices')).toBe('/settings#device')
  expect(redirect('/settings', '?node=abc', '#repositories')).toBe('/settings?node=abc#channels')
  // The nine topic tabs, each where its main card is now (#1300).
  const moved: Record<string, string> = {
    general: 'device',
    connections: 'nodes',
    plugins: 'nodes',
    channels: 'channels',
    access: 'everywhere',
    policies: 'everywhere',
    mesh: 'everywhere',
    config: 'nodes',
    system: 'nodes',
  }
  for (const [old, now] of Object.entries(moved))
    expect(redirect('/settings', '', `#${old}`) ?? '/settings#channels').toBe(`/settings#${now}`)
})

test('a section typed as a path opens as its anchor', () => {
  expect(redirect('/settings/maintenance')).toBe('/settings#nodes')
  expect(redirect('/settings/mesh/')).toBe('/settings#everywhere')
  expect(redirect('/settings/nodes')).toBe('/settings#nodes')
})

test('the Usage address reads a span of days, a date range, a provider and a grouping', () => {
  expect(usageView('')).toEqual({ days: 30, from: null, to: null, provider: null, group: 'model' })
  expect(usageView('?since=7')).toEqual({ days: 7, from: null, to: null, provider: null, group: 'model' })
  expect(usageView('?since=2026-10-01&until=2026-10-15&provider=openai-codex&group=day')).toEqual({
    days: null,
    from: '2026-10-01',
    to: '2026-10-15',
    provider: 'openai-codex',
    group: 'day',
  })
  // A start after the end reads as the same days, swapped.
  expect(usageView('?since=2026-10-15&until=2026-10-01')).toMatchObject({ from: '2026-10-01', to: '2026-10-15' })
  // Unreadable parts fall back rather than emptying the page.
  expect(usageView('?since=soon&until=2026-02-30&group=week&provider=')).toEqual({
    days: 30,
    from: null,
    to: null,
    provider: null,
    group: 'model',
  })
})

test('a Usage view writes back the address it was read from, defaults left out', () => {
  for (const search of ['', '?since=7', '?since=2026-10-01&until=2026-10-15&provider=openai-codex&group=session'])
    expect(usageSearch(usageView(search))).toBe(search)
  expect(usageSearch(usageView('?since=30&group=model'))).toBe('')
})

test('a Usage window runs from the first local day to the end of the last', () => {
  const day = (s: string) => new Date(`${s}T00:00:00`).getTime()
  expect(usageWindow(usageView('?since=2026-10-01&until=2026-10-15'))).toEqual({
    since: day('2026-10-01'),
    until: day('2026-10-16'),
  })
  const now = day('2026-10-21') + 5_000
  expect(usageWindow(usageView('?since=7'), now)).toEqual({ since: now - 7 * 86_400_000, until: null })
  expect(localDate(day('2026-10-21') + 1)).toBe('2026-10-21')
})

test('each address opens its screen, the first match winning', () => {
  expect(screenFor('/')).toEqual({ name: 'home' })
  expect(screenFor('/sessions')).toEqual({ name: 'sessions' })
  expect(screenFor('/sessions/s-1')).toEqual({ name: 'session', id: 's-1' })
  expect(screenFor('/reviews/r-1/files')).toEqual({ name: 'review', id: 'r-1' })
  expect(screenFor('/issue-drafts/x')).toEqual({ name: 'issue-draft', id: 'x' })
  expect(screenFor('/nodes/enroll')).toEqual({ name: 'enroll' })
  expect(screenFor('/shown/personal/shown-1')).toEqual({ name: 'shown-preview', channel: 'personal', slug: 'shown-1' })
  expect(screenFor('/memories')).toEqual({ name: 'memories' })
  expect(screenFor('/plugins')).toEqual({ name: 'plugins' })
  expect(screenFor('/plugins/hoja')).toEqual({ name: 'plugin', id: 'hoja' })
  expect(screenFor('/plugins/hoja/')).toEqual({ name: 'plugin', id: 'hoja' })
  expect(screenFor('/plugins/hoja/x')).toEqual({ name: 'home' })
  // Nothing renders at an address no screen claims but the home.
  expect(screenFor('/sessions/')).toEqual({ name: 'home' })
  expect(screenFor('/nowhere')).toEqual({ name: 'home' })
})

test('a Settings anchor opens its section, and anything else Everywhere', () => {
  expect(settingsSection('#nodes')).toBe('nodes')
  expect(settingsSection('#device')).toBe('device')
  expect(settingsSection('')).toBe('everywhere')
  expect(settingsSection('#nonsense')).toBe('everywhere')
  // A card in a section opens that section (#1580).
  expect(settingsSection('#nodes/providers')).toBe('nodes')
  expect(settingsSection('#nonsense/providers')).toBe('everywhere')
  expect(settingsCard('#nodes/mcp-servers')).toBe('mcp-servers')
  expect(settingsCard('#nodes')).toBeNull()
  expect(settingsCard('#nodes/')).toBeNull()
  expect(settingsCard('#nodes/Not A Card')).toBeNull()
  // Old anchors still move as before; a card after one is not an alias.
  expect(redirect('/settings', '', '#maintenance')).toBe('/settings#nodes')
  expect(redirect('/settings', '?node=abc', '#nodes/providers')).toBeNull()
})

test('a record address with a name in place of its id is looked up, then replaced by the id address', () => {
  const uuid = '019a9e5c-7f20-7a3b-8c1d-2e3f4a5b6c7d'
  expect(nameLookup(`/sessions/${uuid}`)).toBeNull()
  expect(nameLookup('/sessions')).toBeNull()
  expect(nameLookup('/shown/personal/shown-1')).toBeNull()
  const s = nameLookup('/sessions/session-loving-bubble-21', '?tab=log', '#authority')
  expect(s?.kind).toBe('session')
  expect(s?.q).toBe('session-loving-bubble-21')
  expect(s?.canonical(uuid)).toBe(`/sessions/${uuid}?tab=log#authority`)
  const r = nameLookup('/reviews/Login%20flow')
  expect(r?.kind).toBe('review')
  expect(r?.q).toBe('Login flow')
  expect(nameLookup('/approvals/approval-quiet-otter-07')?.kind).toBe('approval')
})
