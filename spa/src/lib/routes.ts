// Where an address that used to name a screen now leads, and which screen a
// current one opens. Bookmarks, links in documents and notifications already
// delivered keep working after a screen moves; the router swaps the address in
// place rather than adding a step to history. Pure, so it tests flat.

import { looksLikeId } from './names'

/**
 * Settings sections that were folded into others, by the anchor they had.
 * Settings was nine tabs by topic; it is four by where a setting applies
 * (#1300), and every old anchor opens the tab that holds its main card.
 */
export const SETTINGS_ALIASES: Record<string, string> = {
  general: 'device',
  connections: 'nodes',
  plugins: 'nodes',
  access: 'everywhere',
  policies: 'everywhere',
  mesh: 'everywhere',
  config: 'nodes',
  system: 'nodes',
  repositories: 'channels',
  devices: 'device',
  data: 'nodes',
  maintenance: 'nodes',
}

/**
 * The current address for `path` (with its `search` and `hash`), or null when
 * it is already current.
 */
export function redirect(path: string, search = '', hash = ''): string | null {
  // Usage was Metrics before it had a rail entry of its own.
  if (path === '/metrics') return `/usage${search}${hash}`
  // Work was a group of tabs; its first tab, the task list, is Tasks now.
  if (path === '/work') return `/tasks${search}${hash}`
  const item = path.match(/^\/work\/([^/]+)$/)
  if (item) return `/tasks/${item[1]}${search}${hash}`
  // Evidence repeated what a task and its review already link: its cards
  // were the task and the review again. What it captured is on the review.
  if (path === '/evidence') return `/tasks`
  // Nodes left the rail: its facts sit in Settings › Everywhere beside the members.
  if (path === '/nodes') return `/settings${search}#everywhere`
  // A section was only ever a hash, but a path is the obvious thing to type.
  const section = path.match(/^\/settings\/([a-z]+)\/?$/)
  if (section) return `/settings${search}#${SETTINGS_ALIASES[section[1]] ?? section[1]}`
  if (path === '/settings') {
    const moved = SETTINGS_ALIASES[hash.slice(1)]
    if (moved) return `/settings${search}#${moved}`
  }
  return null
}

/**
 * Settings' sections, by the anchor that opens each, in the order its nav
 * lists them: where a setting applies (#1300).
 */
export const SETTINGS_SECTIONS = [
  ['everywhere', 'Everywhere'],
  ['channels', 'Channels'],
  ['nodes', 'Nodes'],
  ['device', 'This device'],
] as const

export type SettingsSection = (typeof SETTINGS_SECTIONS)[number][0]

/**
 * The section `hash` opens: Everywhere for none, or for one Settings does not
 * have. `#nodes/providers` is the Nodes section, at its Providers card.
 */
export function settingsSection(hash: string): SettingsSection {
  const section = hash.slice(1).split('/')[0]
  return SETTINGS_SECTIONS.find(([id]) => id === section)?.[0] ?? 'everywhere'
}

/** The card `hash` names in its section (`#nodes/mcp-servers`), or null. */
export function settingsCard(hash: string): string | null {
  const slash = hash.indexOf('/')
  if (slash < 0) return null
  const card = hash.slice(slash + 1)
  return /^[a-z0-9-]+$/.test(card) ? card : null
}

/**
 * The screen App.svelte renders at a current address (see `redirect`). The
 * login gate and a device approval replace whatever this says: they hang on
 * the node's answer and on the fragment, not on the path.
 */
export type Screen =
  | { name: 'doc-preview'; channel: string; slug: string }
  | { name: 'review' | 'approval' | 'issue-draft' | 'promotion' | 'session' | 'task' | 'plugin'; id: string }
  | { name: 'doc'; channel: string; slug: string; edit: boolean }
  | {
      name:
        | 'sessions'
        | 'reviews'
        | 'enroll'
        | 'usage'
        | 'tasks'
        | 'more'
        | 'docs'
        | 'memories'
        | 'schedules'
        | 'plugins'
        | 'settings'
        | 'home'
    }

/** Every screen's name, so a test can hold the screen audit to all of them. */
export const SCREENS = Object.keys({
  'doc-preview': 1,
  review: 1,
  approval: 1,
  'issue-draft': 1,
  promotion: 1,
  session: 1,
  sessions: 1,
  reviews: 1,
  enroll: 1,
  usage: 1,
  task: 1,
  tasks: 1,
  more: 1,
  doc: 1,
  docs: 1,
  memories: 1,
  schedules: 1,
  plugins: 1,
  plugin: 1,
  settings: 1,
  home: 1,
} satisfies Record<Screen['name'], 1>) as Screen['name'][]

export function screenFor(path: string): Screen {
  // First match wins: a session's address also starts with /sessions.
  const preview = path.match(/^\/docs\/([^/]+)\/([^/]+)\/preview$/)
  if (preview) return { name: 'doc-preview', channel: preview[1], slug: preview[2] }
  for (const [prefix, name] of [
    ['reviews', 'review'],
    ['approvals', 'approval'],
    ['issue-drafts', 'issue-draft'],
    ['promotions', 'promotion'],
    ['sessions', 'session'],
  ] as const) {
    const m = path.match(new RegExp(`^/${prefix}/([^/]+)`))
    if (m) return { name, id: m[1] }
  }
  if (path === '/sessions') return { name: 'sessions' }
  if (path === '/reviews') return { name: 'reviews' }
  if (path === '/nodes/enroll') return { name: 'enroll' }
  if (path === '/usage') return { name: 'usage' }
  const task = path.match(/^\/tasks\/([^/]+)/)
  if (task) return { name: 'task', id: task[1] }
  if (path === '/tasks') return { name: 'tasks' }
  if (path === '/more') return { name: 'more' }
  const doc = path.match(/^\/docs\/([^/]+)\/([^/]+)(\/edit)?$/)
  if (doc) return { name: 'doc', channel: doc[1], slug: doc[2], edit: Boolean(doc[3]) }
  if (path.startsWith('/docs')) return { name: 'docs' }
  if (path.startsWith('/memories')) return { name: 'memories' }
  if (path === '/schedules') return { name: 'schedules' }
  const plugin = path.match(/^\/plugins\/([^/]+)\/?$/)
  if (plugin) return { name: 'plugin', id: decodeURIComponent(plugin[1]) }
  if (path === '/plugins') return { name: 'plugins' }
  if (path === '/settings') return { name: 'settings' }
  return { name: 'home' }
}

/** The record screens whose address can carry a name in place of an id. */
const NAMED_SCREENS = [
  ['sessions', 'session'],
  ['reviews', 'review'],
  ['approvals', 'approval'],
  ['tasks', 'task'],
] as const

/** A record address that carries a name (or a prefix) to resolve, rather than an id. */
export interface NameLookup {
  kind: 'session' | 'review' | 'approval' | 'task'
  /** What was typed, decoded. */
  q: string
  /** The address with `{id}` where the name was, for the redirect. */
  canonical: (id: string) => string
}

/**
 * The lookup an address needs, or null when it names its record by id (a
 * UUID, or 64 hex characters for a task) or is no record's address.
 * `/sessions/session-loving-bubble-21` resolves, then the router replaces it
 * with the session's id address.
 */
export function nameLookup(path: string, search = '', hash = ''): NameLookup | null {
  for (const [prefix, kind] of NAMED_SCREENS) {
    const m = path.match(new RegExp(`^/${prefix}/([^/]+)(.*)$`))
    if (!m) continue
    const [, segment, rest] = m
    let q: string
    try {
      q = decodeURIComponent(segment)
    } catch {
      q = segment
    }
    if (looksLikeId(q)) return null
    return { kind, q, canonical: (id) => `/${prefix}/${id}${rest}${search}${hash}` }
  }
  return null
}

/** How the Usage page's breakdown keys its rows, past channel and provider. */
export type UsageGroup = 'model' | 'day' | 'session'

/**
 * What the Usage page shows, as its address carries it: `?since=` is a span
 * of days back from today (7, 30, 90, or any other count) or a first day
 * `YYYY-MM-DD`; `?until=` a last day, inclusive; `?provider=` and `?group=`
 * narrow and key the breakdown. Anything unreadable falls back to the
 * default rather than to an empty page.
 */
export interface UsageView {
  /** Days back from today; null when `from` sets the start. */
  days: number | null
  from: string | null
  to: string | null
  provider: string | null
  group: UsageGroup
}

export const USAGE_DEFAULT_DAYS = 30
const DATE = /^\d{4}-\d{2}-\d{2}$/

function validDate(s: string | null): string | null {
  if (!s || !DATE.test(s)) return null
  const d = new Date(`${s}T00:00:00`)
  return Number.isNaN(d.getTime()) || localDate(d.getTime()) !== s ? null : s
}

/** `YYYY-MM-DD` of the browser's local day holding `ms`. */
export function localDate(ms: number): string {
  const d = new Date(ms)
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
}

/** What the Tasks page shows: a project tab (`all`, `none` or an id) and a search. */
export interface TasksView {
  project: string
  q: string
}

export function tasksView(search: string): TasksView {
  const q = new URLSearchParams(search)
  return { project: q.get('project')?.trim() || 'all', q: q.get('q') ?? '' }
}

/** The query for `view`, leaving out what is already the default. */
export function tasksSearch(view: TasksView): string {
  const q = new URLSearchParams()
  if (view.project !== 'all') q.set('project', view.project)
  if (view.q.trim()) q.set('q', view.q)
  const s = q.toString()
  return s ? `?${s}` : ''
}

export function usageView(search: string): UsageView {
  const q = new URLSearchParams(search)
  const since = q.get('since') ?? ''
  const from = validDate(since)
  const n = /^\d+$/.test(since) ? Number(since) : 0
  const group = q.get('group')
  const until = validDate(q.get('until'))
  // An address whose start is after its end reads as the same days, swapped.
  const swap = from !== null && until !== null && from > until
  return {
    days: from ? null : n > 0 ? n : USAGE_DEFAULT_DAYS,
    from: swap ? until : from,
    to: swap ? from : until,
    provider: q.get('provider')?.trim() || null,
    group: group === 'day' || group === 'session' ? group : 'model',
  }
}

/** The query for `view`, leaving out what is already the default. */
export function usageSearch(view: UsageView): string {
  const q = new URLSearchParams()
  if (view.from) q.set('since', view.from)
  else if (view.days !== null && view.days !== USAGE_DEFAULT_DAYS) q.set('since', String(view.days))
  if (view.to) q.set('until', view.to)
  if (view.provider) q.set('provider', view.provider)
  if (view.group !== 'model') q.set('group', view.group)
  const s = q.toString()
  return s ? `?${s}` : ''
}

/**
 * The window `view` covers, in epoch ms: `[since, until)`, local days in the
 * browser's zone. `until` is null when the window runs to now.
 */
export function usageWindow(view: UsageView, now = Date.now()): { since: number; until: number | null } {
  const dayStart = (s: string) => new Date(`${s}T00:00:00`)
  // The day after the last: a calendar step, so a DST change keeps midnight.
  const end = view.to ? dayStart(view.to) : null
  end?.setDate(end.getDate() + 1)
  const until = end ? end.getTime() : null
  const since = view.from ? dayStart(view.from).getTime() : (until ?? now) - (view.days ?? USAGE_DEFAULT_DAYS) * 86_400_000
  return { since, until }
}
