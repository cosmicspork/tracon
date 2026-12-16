// Schedules as the interface shows them: grouped by the node that keeps
// each one, since that node runs it; their next times and last runs in
// words; the command line that makes the same schedule.

import { formatAge, formatTokens } from './format'
import { generatedName } from './names'
import type { Schedule, ScheduleRule, ScheduleRun } from './types'

const DAY_MS = 86_400_000
const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat']

/** When something due at `ms` comes, from `now`: "now", "in 5m", "in 2h", "Fri", "Dec 24". */
export function untilLabel(ms: number, now: number): string {
  const d = ms - now
  if (d <= 60_000) return 'now'
  if (d < 3_600_000) return `in ${Math.round(d / 60_000)}m`
  if (d < DAY_MS) return `in ${Math.round(d / 3_600_000)}h`
  const at = new Date(ms)
  if (d < 6 * DAY_MS) return DAYS[at.getDay()]
  return at.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })
}

export type Tone = 'ok' | 'crit' | 'run' | 'none'

/** A run as a chip: how long ago, and how it went. */
export function runChip(run: ScheduleRun, now: number): { tone: Tone; text: string; title: string } {
  const ago = `${formatAge(run.fired_ms, now)} ago`
  const by = run.manual ? ' · run by hand' : ''
  switch (run.outcome) {
    case 'starting':
      return { tone: 'run', text: `${ago} · starting`, title: 'Its session is being started' }
    case 'started':
      return { tone: 'run', text: `${ago} · running${by}`, title: 'Its session is still going' }
    case 'succeeded':
      return { tone: 'ok', text: `${ago} · ended${by}`, title: 'Its session ended' }
    case 'skipped':
      return { tone: 'none', text: `${ago} · skipped`, title: run.detail ?? 'Skipped' }
    case 'failed':
      return { tone: 'crit', text: `${ago} · failed${by}`, title: run.detail ?? 'Failed' }
  }
}

/** A schedule's line under its name: the rule, and where it starts. */
export function scheduleMeta(s: Schedule): { text: string; code?: boolean }[] {
  const out: { text: string; code?: boolean }[] = [{ text: ruleWords(s) }]
  const repo = s.start.repo_path.split('/').slice(-1)[0]
  if (repo) out.push({ text: repo, code: true })
  if (s.start.model) out.push({ text: s.start.model, code: true })
  if (s.start.budget_tokens) out.push({ text: `${formatTokens(s.start.budget_tokens)} each run` })
  out.push({ text: s.channel })
  if (s.rule.kind === 'once') out.push({ text: 'removed after it runs' })
  return out
}

/** The rule in words, without the zone when it is the viewer's own. */
export function ruleWords(s: Pick<Schedule, 'rule' | 'describe'>, zone = localZone()): string {
  if (s.rule.kind === 'once') return `once, ${new Date(s.rule.at_ms).toLocaleString(undefined, ONCE)}`
  const words = s.describe ?? ''
  return words.endsWith(` (${zone})`) ? words.slice(0, -(zone.length + 3)) : words
}

const ONCE: Intl.DateTimeFormatOptions = {
  weekday: 'short',
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
}

export function localZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'
  } catch {
    return 'UTC'
  }
}

/** Why the schedule's row is off: paused, or its node out of reach. */
export function heldReason(s: Schedule): string | null {
  if (s.unreachable) return s.unreachable
  if (s.paused) return s.paused.reason ?? 'paused'
  return null
}

export interface NodeGroup {
  node_id: string
  name: string
  here: boolean
  unreachable: string | null
  reported_ms: number | null
  schedules: Schedule[]
}

/** Schedules by the node that keeps them, this node first, then by name. */
export function byNode(schedules: Schedule[]): NodeGroup[] {
  const groups = new Map<string, NodeGroup>()
  for (const s of schedules) {
    let g = groups.get(s.node_id)
    if (!g) {
      g = {
        node_id: s.node_id,
        name: s.node_name ?? generatedName('node', s.node_id),
        here: s.here !== false,
        unreachable: s.unreachable ?? null,
        reported_ms: s.reported_ms ?? null,
        schedules: [],
      }
      groups.set(s.node_id, g)
    }
    g.schedules.push(s)
  }
  for (const g of groups.values()) g.schedules.sort((a, b) => due(a) - due(b) || a.name.localeCompare(b.name))
  return [...groups.values()].sort((a, b) => Number(b.here) - Number(a.here) || a.name.localeCompare(b.name))
}

function due(s: Schedule): number {
  return s.next_due_ms ?? Number.MAX_SAFE_INTEGER
}

/** The next runs across the mesh, soonest first: not paused, with a time. */
export function nextUp(schedules: Schedule[], limit = 5): Schedule[] {
  return schedules
    .filter((s) => !s.paused && s.next_due_ms !== null)
    .sort((a, b) => due(a) - due(b))
    .slice(0, limit)
}

/** The run still going, if the latest run is one. */
export function goingRun(s: Schedule): ScheduleRun | null {
  const r = s.runs[0]
  return r && (r.outcome === 'started' || r.outcome === 'starting') ? r : null
}

function quote(text: string): string {
  const short = text.trim().split('\n')[0]
  const cut = short.length > 60 ? `${short.slice(0, 59)}…` : short
  return `"${cut.replaceAll('"', '\\"')}"`
}

/** A flag's value as a shell reads it: bare when it is safe, else quoted. */
function arg(value: string): string {
  return /^[\w@%+=:,./-]+$/.test(value) ? value : `'${value.replaceAll("'", `'\\''`)}'`
}

/** The command that makes the same schedule from a terminal. */
export function cliForm(
  s: Pick<Schedule, 'rule' | 'start' | 'channel' | 'overlap' | 'pause_after'> & { keep_sandbox?: boolean },
  node?: string,
): string {
  const out = ['tracon schedule add']
  if (node) out.push(`--node ${arg(node)}`)
  if (s.channel !== 'personal') out.push(`--channel ${arg(s.channel)}`)
  out.push(`--repo ${arg(s.start.repo_path)}`)
  if (s.rule.kind === 'once') out.push(`--once ${new Date(s.rule.at_ms).toISOString().slice(0, 16)}Z`)
  else {
    out.push(`--every ${s.rule.unit}`)
    if (s.rule.on) out.push(`--on ${s.rule.on}`)
    out.push(`--at ${s.rule.at}`, `--tz ${arg(s.rule.tz)}`)
  }
  if (s.start.phase === 'plan') out.push('--phase plan')
  if (s.start.model) out.push(`--model ${arg(s.start.model)}`)
  if (s.start.budget_tokens) out.push(`--budget ${s.start.budget_tokens}`)
  if (s.start.execute_on) out.push(`--runs-on ${arg(s.start.execute_on)}`)
  if (s.overlap === 'start') out.push('--overlap start')
  if (s.pause_after) out.push(`--pause-after ${s.pause_after}`)
  if (s.keep_sandbox) out.push('--keep-sandbox')
  out.push(quote(s.start.prompt))
  return out.join(' ')
}

/** What the composer's "when" picker and the editor hold. */
export interface WhenForm {
  mode: 'now' | 'once' | 'repeat'
  unit: 'hour' | 'day' | 'weekday' | 'week'
  /** `HH:MM`, or `MM` for an hour. */
  at: string
  on: 'mon' | 'tue' | 'wed' | 'thu' | 'fri' | 'sat' | 'sun'
  tz: string
  /** A `datetime-local` value, in the browser's zone. */
  once: string
  overlap: 'skip' | 'start'
}

export function defaultWhen(): WhenForm {
  return { mode: 'now', unit: 'day', at: '09:00', on: 'mon', tz: localZone(), once: '', overlap: 'skip' }
}

/** The rule a "when" form gives, or why it gives none. */
export function ruleOf(f: WhenForm): ScheduleRule | string {
  if (f.mode === 'once') {
    const at = Date.parse(f.once)
    return Number.isFinite(at) ? { kind: 'once', at_ms: at } : 'say when: a date and time'
  }
  const at = f.at.trim()
  if (f.unit === 'hour' ? !/^:?\d{2}$/.test(at) : !/^\d{1,2}:\d{2}$/.test(at))
    return f.unit === 'hour' ? 'give the minute past the hour, 00 to 59' : 'give a time of day, HH:MM'
  return {
    kind: 'every',
    unit: f.unit,
    at: f.unit === 'hour' ? at.replace(/^:/, '') : at,
    tz: f.tz.trim() || localZone(),
    ...(f.unit === 'week' ? { on: f.on } : {}),
  }
}

/** A form holding a schedule's rule. */
export function whenOf(rule: ScheduleRule, overlap: 'skip' | 'start'): WhenForm {
  const f = { ...defaultWhen(), overlap }
  if (rule.kind === 'once') {
    const d = new Date(rule.at_ms)
    const pad = (n: number) => String(n).padStart(2, '0')
    f.mode = 'once'
    f.once = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`
    return f
  }
  return { ...f, mode: 'repeat', unit: rule.unit, at: rule.at, tz: rule.tz, on: rule.on ?? 'mon' }
}

const UNIT_WORDS: Record<WhenForm['unit'], string> = { hour: 'hour', day: 'day', weekday: 'weekday', week: 'week' }
const DAY_WORDS: Record<WhenForm['on'], string> = {
  mon: 'Monday',
  tue: 'Tuesday',
  wed: 'Wednesday',
  thu: 'Thursday',
  fri: 'Friday',
  sat: 'Saturday',
  sun: 'Sunday',
}

/** The composer segment's label: "now", "every day at 06:00", "once, Fri 18:00". */
export function whenLabel(f: WhenForm): string {
  if (f.mode === 'now') return 'now'
  if (f.mode === 'once') {
    const at = Date.parse(f.once)
    return Number.isFinite(at) ? `once, ${new Date(at).toLocaleString(undefined, ONCE)}` : 'once, later'
  }
  if (f.unit === 'hour') return `every hour at :${f.at.replace(/^:/, '')}`
  if (f.unit === 'week') return `every ${DAY_WORDS[f.on]} at ${f.at}`
  return `every ${UNIT_WORDS[f.unit]} at ${f.at}`
}
