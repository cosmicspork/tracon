// The approval page for a plugin's tool call or a card a plugin raised: the
// head in words, what Allow does, the changes a preview names, the rows a
// statement changes, and the stack of approvals from the same agent and
// plugin. Pure, so each piece is tested on its own; routes/Approval.svelte
// draws them.

import { wordCounts, wordDiff, type WordPart } from '@tracon/ui/word-diff'
import { previewedBy, type ApprovalDetails } from './approval'
import { nameOf } from './names'
import { diffLines as diffTextLines } from './text-diff'
import type { PluginCard } from './plugin-card'
import type { Permission } from './types'

// ---- the preview's structured members (docs/reference/plugins.md) --------

export type PreviewChange =
  | {
      field: string
      kind: 'text' | 'prose'
      /** Null for a field that had no value. */
      before: string | null
      after: string
      /** An `x-tracon-format` the text is written in (`jira_wiki`); Markdown when absent. */
      format?: string
      /** The call argument an edit of this field writes to; absent: not editable. */
      argument?: string
    }
  | { field: string; kind: 'set'; before: string[] | null; after: string[]; format?: string; argument?: string }

export type Cell = string | number | boolean | null

export interface PreviewTable {
  columns: string[]
  rows: Cell[][]
  /** A changed column's value after the statement, or the expression computing it per row. */
  set: Record<string, { after: Cell } | { expression: string }>
}

const isStrings = (v: unknown): v is string[] => Array.isArray(v) && v.every((s) => typeof s === 'string')
const isCell = (v: unknown): v is Cell => v === null || ['string', 'number', 'boolean'].includes(typeof v)
const optionalString = (v: unknown) => v === undefined || v === null || typeof v === 'string'

/**
 * A preview's `changes`, or null when it sent none or sent one the contract
 * does not allow: the page then shows the preview's `body`. The node drops a
 * malformed member before the page sees it; this is the same check, so a
 * page reading an older node's answer cannot draw half of one.
 */
export function parseChanges(v: unknown): PreviewChange[] | null {
  if (!Array.isArray(v) || v.length === 0) return null
  const out: PreviewChange[] = []
  for (const c of v) {
    if (!c || typeof c !== 'object') return null
    const e = c as Record<string, unknown>
    if (typeof e.field !== 'string' || e.field === '') return null
    if (!optionalString(e.format) || !optionalString(e.argument)) return null
    const extra = {
      ...(typeof e.format === 'string' ? { format: e.format } : {}),
      ...(typeof e.argument === 'string' ? { argument: e.argument } : {}),
    }
    const before = e.before ?? null
    if (e.kind === 'text' || e.kind === 'prose') {
      if (!(before === null || typeof before === 'string') || typeof e.after !== 'string') return null
      out.push({ field: e.field, kind: e.kind, before, after: e.after, ...extra })
    } else if (e.kind === 'set') {
      if (!(before === null || isStrings(before)) || !isStrings(e.after)) return null
      out.push({ field: e.field, kind: 'set', before, after: e.after, ...extra })
    } else {
      return null
    }
  }
  return out
}

/** A preview's `table`, or null when it sent none or one the contract does not allow. */
export function parseTable(v: unknown): PreviewTable | null {
  if (!v || typeof v !== 'object') return null
  const t = v as Record<string, unknown>
  if (!isStrings(t.columns) || t.columns.length === 0 || !Array.isArray(t.rows)) return null
  const columns = t.columns
  const rows: Cell[][] = []
  for (const r of t.rows) {
    if (!Array.isArray(r) || r.length !== columns.length || !r.every(isCell)) return null
    rows.push(r)
  }
  const set: PreviewTable['set'] = {}
  if (t.set !== undefined && t.set !== null) {
    if (typeof t.set !== 'object' || Array.isArray(t.set)) return null
    for (const [column, value] of Object.entries(t.set as Record<string, unknown>)) {
      if (!columns.includes(column) || !value || typeof value !== 'object') return null
      const s = value as Record<string, unknown>
      const keys = Object.keys(s)
      if (keys.length === 1 && 'after' in s && isCell(s.after)) set[column] = { after: s.after }
      else if (keys.length === 1 && typeof s.expression === 'string') set[column] = { expression: s.expression }
      else return null
    }
  }
  return { columns, rows, set }
}

/** A cell as the table shows it: `null` for SQL's NULL, never an empty cell. */
export function cellText(v: Cell): string {
  return v === null ? 'null' : String(v)
}

/** A changed column's header suffix and each cell's value after the statement. */
export function afterOf(set: PreviewTable['set'][string]): string {
  return 'after' in set ? cellText(set.after) : set.expression
}

// ---- the head --------------------------------------------------------------

/** The call argument that names what a plugin call acts on: an issue `key`, a database `profile`. */
export function pluginTarget(args: Record<string, unknown>): string | null {
  for (const k of ['key', 'profile', 'project']) {
    const v = args[k]
    if (typeof v === 'string' && v !== '') return v
  }
  return null
}

/** The site a preview's summary names (`update WRK-12 on acme.atlassian.net`), if it names one. */
export function previewSite(summary: string | null | undefined): string | null {
  const m = summary?.match(/\bon\s+(?:https?:\/\/)?([\w.-]+\.[a-z]{2,})\b/i)
  return m ? m[1] : null
}

/**
 * A preview summary with the "<tool> <target> on <site>" it opens with taken
 * off, since the head already says those: "3 rows" of "write on books: 3
 * rows", "" of "update WRK-12 on acme.atlassian.net".
 */
export function trimSummary(summary: string, tool: string, target: string | null): string {
  const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const parts = [esc(tool)]
  if (target) parts.push(`(?:\\s+(?:on\\s+)?${esc(target)})?`)
  const lead = new RegExp(`^${parts.join('')}(?:\\s+on\\s+\\S+)?\\s*[:·—-]?\\s*`, 'i')
  return summary.replace(lead, '').trim()
}

/** The words after the plugin, tool and target in a title the node made ("jira-review: update WRK-1 · Fix it"). */
export function boundedLine(title: string, plugin: string | null): string {
  const at = title.indexOf(' · ')
  if (plugin && title.startsWith(plugin) && at >= 0) return title.slice(at + 3).trim()
  return title
}

export interface HeadTitle {
  /** What the call acts on, as a chip before the words; null for none. */
  subject: string | null
  text: string
}

/**
 * The head's title in words, never JSON. A plugin call: its target, then the
 * preview's summary without what the head already says, or the new summary a
 * call that changes one sets (a jira-review update). Before a preview: the
 * node's bounded first line. A card a plugin raised: its own title.
 */
export function headTitle(
  details: Pick<ApprovalDetails, 'approval' | 'plugin' | 'server' | 'preview'>,
  args: Record<string, unknown>,
  card: PluginCard | null,
  changes: PreviewChange[] | null,
): HeadTitle {
  if (card) return { subject: null, text: card.title || details.approval.title }
  const p = previewedBy(details)
  if (!p) return { subject: null, text: details.approval.title }
  const subject = pluginTarget(args)
  const summaryChange = changes?.find((c) => c.field === 'summary' && c.kind === 'text')
  if (summaryChange && summaryChange.kind === 'text') return { subject, text: summaryChange.after }
  if (p.tool === 'update' && typeof args.summary === 'string' && args.summary.trim()) {
    return { subject, text: args.summary.trim().split('\n')[0] }
  }
  const preview = details.preview
  const words = preview?.status === 'shown' ? trimSummary(preview.summary.split('\n')[0], p.tool, subject) : ''
  if (typeof args.sql === 'string') {
    const m = args.sql.match(/^\s*(update|insert\s+into|delete\s+from|merge\s+into)\s+([\w."]+)/i)
    if (m) return { subject, text: `${m[1].split(/\s+/)[0].toUpperCase()} ${m[2]}${words ? ` · ${words}` : ''}` }
  }
  if (words) return { subject, text: words }
  for (const k of ['summary', 'title']) {
    const v = args[k]
    if (typeof v === 'string' && v.trim()) return { subject, text: v.trim().split('\n')[0] }
  }
  const line = boundedLine(details.approval.title, p.name)
  return { subject, text: /[{[]"/.test(line) ? `${p.tool}${subject ? '' : ' call'}` : line }
}

/** The agent an approval was asked for, as the meta line names it: "external" once, or the session. */
export function agentOf(
  details: Pick<ApprovalDetails, 'approval' | 'lane'>,
  card: PluginCard | null,
): string {
  if (card?.requestedFor) {
    const r = card.requestedFor
    return r.session ? nameOf('session', r.session) : r.harness ?? 'an agent'
  }
  if (details.approval.session_id) return nameOf('session', details.approval.session_id)
  return details.lane ?? details.approval.lane ?? 'an external agent'
}

/** The meta line under the title: plugin and build, tool, agent, channel; the id is drawn after it. */
export function metaParts(
  details: Pick<ApprovalDetails, 'approval' | 'lane' | 'plugin' | 'server'>,
  card: PluginCard | null,
): string[] {
  const a = details.approval
  const p = details.plugin
  const head = card
    ? [`${card.plugin}${card.version ? ` ${card.version}` : ''}`, 'raised by the plugin']
    : p
      ? [`${p.name} ${p.version}`, p.tool]
      : details.server
        ? [`MCP server ${details.server.name}`, details.server.tool]
        : [a.tool]
  return [...head, agentOf(details, card), a.channel]
}

/** One run of the Allow sentence: plain words, or a name in bold. */
export type Words = { text: string; bold?: boolean }[]

/** The words a card a plugin raised uses for what it will do ("asks to create a project in resume"), if any. */
export function cardWording(card: PluginCard): string | null {
  const first = (card.summary ?? '').split('\n')[0].replace(/\*\*|__|`/g, '')
  const m = first.match(/\basks to\s+(.+?)\.?\s*$/i)
  return m ? m[1] : null
}

/**
 * The one sentence under the meta line on what Allow does. A plugin call
 * writes to its target with the credential it is lent, and the stale clause
 * appears only when the preview came with a token; a card a plugin raised
 * runs nothing on the node; a grant grants.
 */
export function allowSentence(
  details: Pick<ApprovalDetails, 'plugin' | 'server' | 'preview' | 'options'>,
  args: Record<string, unknown>,
  card: PluginCard | null,
  grant: boolean,
): Words {
  if (card) {
    const wording = cardWording(card)
    return [
      { text: `Allowing tells ${card.plugin} to ${wording ?? 'go ahead'}. Nothing runs on the node.` },
    ]
  }
  if (grant) return [{ text: 'Allowing grants it.' }]
  const p = details.plugin
  if (!p && details.server) {
    const words: Words = [{ text: 'Allowing makes this call to ' }, { text: details.server.name, bold: true }, { text: '.' }]
    if (details.preview?.status === 'shown' && details.preview.token_sha256) {
      words.push({ text: ' If what it changes moves first, it is refused.' })
    }
    return words
  }
  if (!p) return [{ text: 'Allowing runs it.' }]
  const target = pluginTarget(args)
  const preview = details.preview?.status === 'shown' ? details.preview : null
  const site = previewSite(preview?.summary)
  const credential = p.credentials.find((c) => c.bindings.length > 0)
  const words: Words = []
  if (args.sql !== undefined && typeof args.sql === 'string') {
    words.push({ text: 'Allowing runs this one statement' })
    if (credential) {
      words.push({ text: ' with the ' }, { text: target ?? credential.bindings[0], bold: true }, { text: ' write account' })
      if (credential.lend === 'approved') words.push({ text: ', which is lent for this call only' })
    }
    words.push({ text: '.' })
    if (preview?.token_sha256) words.push({ text: ' If any of the rows below change first, it is refused and nothing is written.' })
    return words
  }
  words.push({ text: p.hint === 'read' ? 'Allowing runs this read against ' : 'Allowing writes these changes to ' })
  if (target) words.push({ text: target, bold: true })
  else words.push({ text: `what ${p.name} names` })
  if (site) words.push({ text: ` on ${site}` })
  if (credential) words.push({ text: ' with your ' }, { text: credential.name, bold: true }, { text: ' credential' })
  words.push({ text: '.' })
  if (preview?.token_sha256) {
    words.push({ text: ` If ${target ?? 'it'} changed after the agent read it, nothing is written.` })
  }
  return words
}

// ---- cards a plugin raised ------------------------------------------------

/** The agent's note in a card's summary (hoja quotes it as `> …`), or null. */
export function cardNote(card: PluginCard): string | null {
  const quoted = (card.summary ?? '')
    .split('\n')
    .filter((l) => l.startsWith('>'))
    .map((l) => l.replace(/^>\s?/, ''))
    .join(' ')
    .trim()
  return quoted || null
}

/** Whether a card's summary marks it stale (hoja's `**Stale**`): the record moved since the agent read it. */
export function cardStale(card: PluginCard | null): boolean {
  return !!card?.summary && /\*\*stale\*\*/i.test(card.summary)
}

// ---- the fallback: a preview body with a diff in it ---------------------

export type DiffLine = { kind: 'add' | 'del' | 'same' | 'head'; text: string }

export type BodyPart = { kind: 'markdown'; text: string } | { kind: 'diff'; lines: DiffLine[] }

/**
 * A preview `body` split into its Markdown and its fenced `diff` blocks, each
 * diff line marked: `-` red, `+` green, with whitespace before the sign
 * allowed (jira-review indents them under each field's name), a line ending
 * in `:` at the margin a field's name.
 */
export function bodyParts(body: string): BodyPart[] {
  const out: BodyPart[] = []
  const fence = /^```diff[^\n]*\n([\s\S]*?)^```[^\n]*$/gm
  let at = 0
  for (const m of body.matchAll(fence)) {
    const before = body.slice(at, m.index)
    if (before.trim()) out.push({ kind: 'markdown', text: before })
    out.push({ kind: 'diff', lines: diffLines(m[1]) })
    at = (m.index ?? 0) + m[0].length
  }
  const rest = body.slice(at)
  if (rest.trim()) out.push({ kind: 'markdown', text: rest })
  return out
}

export function diffLines(text: string): DiffLine[] {
  return text
    .replace(/\n$/, '')
    .split('\n')
    .map((line): DiffLine => {
      const m = line.match(/^(\s*)([-+])\s?(.*)$/)
      if (m && !/^\s*(---|\+\+\+)/.test(line)) return { kind: m[2] === '+' ? 'add' : 'del', text: m[3] }
      if (/^\S.*:\s*$/.test(line)) return { kind: 'head', text: line.replace(/:\s*$/, '') }
      return { kind: 'same', text: line.replace(/^ {2,4}/, '') }
    })
}

/** A statement's preview body without the statement itself, which the page shows in its own section. */
export function withoutStatement(body: string): string {
  return body.replace(/^```sql[^\n]*\n[\s\S]*?^```[^\n]*\n?/m, '').replace(/^With `:[\s\S]*?\.\n/m, '').trim()
}

/** The number of rows a statement's preview says it changes (`**3 row(s) would change.**`), if it says. */
export function rowCount(body: string | null | undefined): number | null {
  const m = body?.match(/(\d[\d,]*)\s+row\(?s?\)?\s+would change/i)
  return m ? Number(m[1].replace(/,/g, '')) : null
}

// ---- a statement's bound parameters, shown in place ----------------------

export type SqlPiece = { kind: 'sql'; text: string } | { kind: 'param'; name: string; value: string }

/** The statement split at each `:name` it binds, with the value it is bound to. Unknown names stay SQL. */
export function sqlPieces(sql: string, params: unknown): SqlPiece[] {
  const values = params && typeof params === 'object' && !Array.isArray(params) ? (params as Record<string, unknown>) : {}
  const out: SqlPiece[] = []
  let at = 0
  for (const m of sql.matchAll(/(?<![:\w]):([A-Za-z_]\w*)/g)) {
    if (!(m[1] in values)) continue
    if (m.index! > at) out.push({ kind: 'sql', text: sql.slice(at, m.index) })
    const v = values[m[1]]
    out.push({ kind: 'param', name: m[1], value: typeof v === 'string' ? `'${v}'` : JSON.stringify(v) })
    at = m.index! + m[0].length
  }
  if (at < sql.length) out.push({ kind: 'sql', text: sql.slice(at) })
  return out
}

/** The statement's verb, for its section's count: `UPDATE`, `DELETE`, `INSERT`. */
export function sqlVerb(sql: string): string {
  return sql.trim().split(/\s+/)[0]?.toUpperCase() ?? ''
}

// ---- the stack --------------------------------------------------------------

export interface StackItem {
  id: string
  /** What it acts on, as its pill names it. */
  target: string
  tool: string
  created_ms: number
}

export interface Stack {
  items: StackItem[]
  /** The current approval's place in `items`. */
  index: number
  agent: string
  plugin: string
}

type Asked = { tool: string; arguments: Record<string, unknown>; approval_id: string; lane: string | null }

function asked(p: Permission): Asked | null {
  if (!p.raw_input) return null
  try {
    const v = JSON.parse(p.raw_input) as Record<string, unknown>
    if (typeof v.approval_id !== 'string' || typeof v.tool !== 'string') return null
    const args = v.arguments && typeof v.arguments === 'object' ? (v.arguments as Record<string, unknown>) : {}
    return { tool: v.tool, arguments: args, approval_id: v.approval_id, lane: typeof v.lane === 'string' ? v.lane : null }
  } catch {
    return null
  }
}

/** The plugin a call or a card belongs to, and the tool its pill names. */
export function pluginOf(tool: string, args: Record<string, unknown>): { plugin: string; tool: string } | null {
  if (tool === 'plugin_card') {
    return typeof args.plugin === 'string' ? { plugin: args.plugin, tool: 'card' } : null
  }
  const at = tool.indexOf('__')
  return at > 0 ? { plugin: tool.slice(0, at), tool: tool.slice(at + 2) } : null
}

function stackTarget(tool: string, args: Record<string, unknown>): string {
  if (tool === 'plugin_card') {
    const t = typeof args.title === 'string' ? args.title : 'card'
    return t.length > 28 ? `${t.slice(0, 27)}…` : t
  }
  return pluginTarget(args) ?? ''
}

/**
 * The other approvals waiting from the same agent through the same plugin,
 * oldest first, with this one among them: what the strip above the head
 * lists. Null when this one is alone, or is not a plugin's.
 */
export function stackOf(
  waiting: readonly Permission[],
  current: { id: string; tool: string; args: Record<string, unknown>; session_id: string | null; lane: string | null; created_ms: number },
): Stack | null {
  const mine = pluginOf(current.tool, current.args)
  if (!mine) return null
  const agent = current.session_id ?? current.lane ?? 'external'
  const items: StackItem[] = []
  for (const p of waiting) {
    if (p.state !== 'new') continue
    const a = asked(p)
    if (!a || a.approval_id === current.id) continue
    const theirs = pluginOf(a.tool, a.arguments)
    if (!theirs || theirs.plugin !== mine.plugin) continue
    if ((p.session_id ?? a.lane ?? 'external') !== agent) continue
    items.push({ id: a.approval_id, target: stackTarget(a.tool, a.arguments), tool: theirs.tool, created_ms: p.created_ms })
  }
  if (items.length === 0) return null
  items.push({ id: current.id, target: stackTarget(current.tool, current.args), tool: mine.tool, created_ms: current.created_ms })
  items.sort((x, y) => x.created_ms - y.created_ms || x.id.localeCompare(y.id))
  return {
    items,
    index: items.findIndex((i) => i.id === current.id),
    agent: current.session_id ? nameOf('session', current.session_id) : (current.lane ?? 'external'),
    plugin: mine.plugin,
  }
}

/** The approval after this one in its stack, wrapping to the first; null without a stack. */
export function nextInStack(stack: Stack | null): string | null {
  if (!stack || stack.items.length < 2) return null
  return stack.items[(stack.index + 1) % stack.items.length].id
}

/** The approval before this one, wrapping to the last; null without a stack. */
export function prevInStack(stack: Stack | null): string | null {
  if (!stack || stack.items.length < 2) return null
  return stack.items[(stack.index - 1 + stack.items.length) % stack.items.length].id
}

// ---- an edit in place -------------------------------------------------------

/** What the operator's edit of a field did to the agent's text, by line: "you removed one line". */
export function editSummary(agent: string, mine: string): { removed: string[]; added: string[]; words: string } {
  const a = agent.split('\n')
  const b = mine.split('\n')
  const removed = a.filter((l) => l.trim() && !b.includes(l))
  const added = b.filter((l) => l.trim() && !a.includes(l))
  const n = (k: number) => (k === 1 ? 'one line' : `${k} lines`)
  const said = [removed.length ? `you removed ${n(removed.length)}` : '', added.length ? `you added ${n(added.length)}` : '']
    .filter(Boolean)
    .join(', ')
  return { removed, added, words: said || (agent === mine ? 'no change from the agent’s text' : 'you changed the wording') }
}

/** When the page read a preview, as the changes section names it: "30 Nov 14:02". */
export function readAt(ms: number): string {
  const d = new Date(ms)
  const month = d.toLocaleString('en-GB', { month: 'short' })
  const hh = String(d.getHours()).padStart(2, '0')
  const mm = String(d.getMinutes()).padStart(2, '0')
  return `${d.getDate()} ${month} ${hh}:${mm}`
}

/** The view toggle's options: the changes, the result, and the source when a field is in a format other than Markdown. */
export function viewOptions(
  formats: (string | undefined | null)[],
  phone: boolean,
): { value: 'changes' | 'result' | 'source'; label: string }[] {
  const source = formats.find((f) => f && f !== 'markdown')
  const label = source ? `${source.replace(/_wiki$/, ' wiki').replace(/_/g, ' ').replace(/^jira /, '')} source` : null
  if (phone) return [{ value: 'changes', label: 'changes' }, { value: 'result', label: 'result' }]
  return [
    { value: 'changes', label: 'changes' },
    { value: 'result', label: 'as it will read' },
    ...(label ? [{ value: 'source' as const, label }] : []),
  ]
}

// ---- prose, rendered once with its changes inline -------------------------

const INS = ''
const DEL = ''
const INS_END = ''
const DEL_END = ''

const mark = (parts: WordPart[]) =>
  parts.map((p) => (p.kind === 'add' ? INS + p.text + INS_END : p.kind === 'del' ? DEL + p.text + DEL_END : p.text)).join('')

/** A Markdown line's block marker (a list bullet, a heading's hashes) and what follows it. */
function splitBlock(line: string): [string, string] {
  const m = line.match(/^(\s*(?:[-*+]|\d+[.)]|#{1,6}|>)\s+)(.*)$/)
  return m ? [m[1], m[2]] : ['', line]
}

/**
 * Prose before and after, as Markdown, made into one Markdown text with each
 * word put in or taken out marked, for `markedHtml` to show once rendered: a
 * changed line is diffed by word against the line it replaced, a new line
 * marked whole, a removed one struck whole. Also how many words went each way.
 */
export function proseDiff(before: string, after: string): { markdown: string; added: number; removed: number } {
  const lines = diffTextLines(before, after)
  const out: string[] = []
  let added = 0
  let removed = 0
  for (let i = 0; i < lines.length; ) {
    if (lines[i].kind === 'same') {
      out.push(lines[i].text)
      i++
      continue
    }
    const dels: string[] = []
    const adds: string[] = []
    while (i < lines.length && lines[i].kind !== 'same') {
      if (lines[i].kind === 'del') dels.push(lines[i].text)
      else adds.push(lines[i].text)
      i++
    }
    const pairs = Math.min(dels.length, adds.length)
    for (let k = 0; k < pairs; k++) {
      const parts = wordDiff(dels[k], adds[k])
      const c = wordCounts(parts)
      added += c.added
      removed += c.removed
      out.push(mark(parts))
    }
    for (const line of adds.slice(pairs)) {
      const [lead, rest] = splitBlock(line)
      added += wordCounts(wordDiff('', rest)).added
      out.push(rest.trim() ? lead + INS + rest + INS_END : line)
    }
    for (const line of dels.slice(pairs)) {
      const [lead, rest] = splitBlock(line)
      removed += wordCounts(wordDiff(rest, '')).removed
      if (rest.trim()) out.push(lead + DEL + rest + DEL_END)
    }
  }
  return { markdown: out.join('\n'), added, removed }
}

/** Rendered HTML of `proseDiff`'s Markdown with its marks made `<ins>` and `<del>`. */
export function markedHtml(html: string): string {
  return html.replaceAll(INS, '<ins>').replaceAll(INS_END, '</ins>').replaceAll(DEL, '<del>').replaceAll(DEL_END, '</del>')
}

/** Text with `proseDiff`'s marks taken out: what it reads as once applied. */
export function unmarked(text: string): string {
  return text.replace(new RegExp(`${DEL}[^${DEL_END}]*${DEL_END}`, 'g'), '').replace(new RegExp(`[${INS}${INS_END}]`, 'g'), '')
}

// ---- the fallback's diff, read back into fields ---------------------------

export interface DiffSection {
  /** The field the plugin's diff names (`description:`), or null for lines before any. */
  field: string | null
  lines: DiffLine[]
  /** The field's text before and after, read back from the diff's lines. */
  before: string
  after: string
}

/**
 * A plugin's diff split at each field it names (jira-review heads each with
 * `name:` at the margin), with each field's text before and after read back
 * from its unchanged, removed and added lines: what lets the page show a
 * prose field once, as prose with its changes, rather than as a diff and
 * again as its text.
 */
export function diffSections(lines: DiffLine[]): DiffSection[] {
  const out: DiffSection[] = []
  let current: DiffSection | null = null
  for (const l of lines) {
    if (l.kind === 'head') {
      current = { field: l.text, lines: [], before: '', after: '' }
      out.push(current)
      continue
    }
    if (!current) {
      current = { field: null, lines: [], before: '', after: '' }
      out.push(current)
    }
    current.lines.push(l)
  }
  for (const s of out) {
    s.before = s.lines.filter((l) => l.kind !== 'add').map((l) => l.text).join('\n')
    s.after = s.lines.filter((l) => l.kind !== 'del').map((l) => l.text).join('\n')
  }
  return out
}

/** One row of the changes section: a field and its value, drawn by components/approval/FieldRows.svelte. */
export type FieldRow =
  | { kind: 'text'; field: string; before: string | null; after: string; argument: string | null }
  | {
      kind: 'prose'
      field: string
      /** The text before and after as Markdown; null while its rendering is not known. */
      beforeMd: string | null
      afterMd: string | null
      /** The text after as the plugin writes it, for the source view. */
      afterSource: string
      format: string | null
      argument: string | null
    }
  | { kind: 'set'; field: string; before: string[] | null; after: string[]; argument: string | null }
  | { kind: 'lines'; field: string | null; lines: DiffLine[]; argument: string | null }
  | { kind: 'markdown'; field: string | null; text: string }
  | { kind: 'kv'; field: string | null; rows: { key: string; value: string }[] }

/** What `changeRows` reads: the preview, the card, and the arguments as they stand. */
export interface RowInputs {
  changes: PreviewChange[] | null
  /** The preview's body, read when it sent no `changes`. */
  body: string | null
  card: PluginCard | null
  /** The arguments as the agent sent them, and as they stand with the operator's edits. */
  original: Record<string, unknown>
  current: Record<string, unknown>
  /** The arguments the operator may edit in place. */
  editable: ReadonlySet<string>
  /** Arguments that are prose, and the format they are written in (null: Markdown). */
  prose: readonly string[]
  format: string | null
  /** A text in `format` as Markdown, or null while that is not known. */
  md: (text: string) => string | null
  /** No preview to read: show the call's arguments themselves. */
  asked?: boolean
}

/**
 * The changes section's rows, and the "against WRK-1 as updated …" line a
 * plugin's diff opens with, for the section's hint. A preview's `changes`
 * when it sent them; else its body's diff read back into fields, each prose
 * field once, as prose with its changes; else a card's own blocks.
 */
export function changeRows(i: RowInputs): { rows: FieldRow[]; against: string | null } {
  const textOf = (arg: string | null, fallback: string) =>
    arg !== null && typeof i.current[arg] === 'string' ? (i.current[arg] as string) : fallback
  const editable = (arg: string | null | undefined) => (arg && i.editable.has(arg) ? arg : null)
  const mdOf = (text: string, format: string | null | undefined) =>
    !format || format === 'markdown' ? text : i.md(text)

  if (i.changes) {
    const rows = i.changes.map((c): FieldRow => {
      const arg = editable(c.argument)
      if (c.kind === 'set') return { kind: 'set', field: c.field, before: c.before, after: c.after, argument: arg }
      const after = textOf(c.argument ?? null, c.after)
      if (c.kind === 'text') return { kind: 'text', field: c.field, before: c.before, after, argument: arg }
      return {
        kind: 'prose',
        field: c.field,
        beforeMd: c.before === null ? '' : mdOf(c.before, c.format),
        afterMd: mdOf(after, c.format),
        afterSource: after,
        format: c.format ?? null,
        argument: arg,
      }
    })
    return { rows, against: null }
  }

  if (i.body) {
    const rows: FieldRow[] = []
    let against: string | null = null
    for (const part of bodyParts(i.body)) {
      if (part.kind === 'markdown') {
        rows.push({ kind: 'markdown', field: null, text: part.text })
        continue
      }
      for (const s of diffSections(part.lines)) {
        if (s.field === null) {
          const said = s.lines.filter((l) => l.text.trim())
          const head = said.find((l) => l.kind === 'same' && /^against\s/.test(l.text))
          if (head) against = head.text.replace(/^against\s+/, '')
          const rest = said.filter((l) => l !== head)
          if (rest.length) rows.push({ kind: 'lines', field: null, lines: rest, argument: null })
          continue
        }
        const arg = Object.hasOwn(i.original, s.field) ? s.field : null
        if (arg !== null && i.prose.includes(arg) && typeof i.current[arg] === 'string') {
          const after = i.current[arg] as string
          rows.push({
            kind: 'prose',
            field: s.field,
            beforeMd: mdOf(s.before, i.format),
            afterMd: mdOf(after, i.format),
            afterSource: after,
            format: i.format,
            argument: editable(arg),
          })
          continue
        }
        const dels = s.lines.filter((l) => l.kind === 'del')
        const adds = s.lines.filter((l) => l.kind === 'add')
        const oneLine = dels.length <= 1 && adds.length === 1 && s.lines.length === dels.length + adds.length
        if (arg !== null && typeof i.current[arg] === 'string' && oneLine) {
          rows.push({
            kind: 'text',
            field: s.field,
            before: dels.length ? dels[0].text : null,
            after: i.current[arg] as string,
            argument: editable(arg),
          })
          continue
        }
        rows.push({ kind: 'lines', field: s.field, lines: s.lines.filter((l, n, all) => l.text.trim() || n < all.length - 1), argument: null })
      }
    }
    return { rows, against }
  }

  if (i.asked) {
    // No preview to read: the call's own arguments, as they will be sent.
    const rows: FieldRow[] = []
    for (const [k, v] of Object.entries(i.current)) {
      if (v === null || v === undefined || v === '' || (Array.isArray(v) && v.length === 0)) continue
      if (typeof v === 'string' && i.prose.includes(k)) {
        rows.push({ kind: 'prose', field: k, beforeMd: null, afterMd: mdOf(v, i.format), afterSource: v, format: i.format, argument: editable(k) })
      } else if (typeof v === 'string') {
        rows.push({ kind: 'text', field: k, before: v, after: v, argument: editable(k) })
      } else if (Array.isArray(v) && v.every((x) => typeof x === 'string')) {
        rows.push({ kind: 'set', field: k, before: v, after: v, argument: null })
      } else {
        rows.push({ kind: 'kv', field: k, rows: [{ key: '', value: JSON.stringify(v) }] })
      }
    }
    return { rows, against: null }
  }

  if (i.card) {
    const rows = i.card.content.map((b): FieldRow => {
      const field = b.title ?? null
      switch (b.format) {
        case 'table':
          return { kind: 'kv', field, rows: b.rows }
        case 'word_diff':
          return { kind: 'text', field: field ?? 'text', before: b.before, after: b.after, argument: null }
        case 'markdown':
          return { kind: 'markdown', field, text: b.text }
        case 'diff':
          return { kind: 'lines', field, lines: diffLines(b.text), argument: null }
        default:
          return { kind: 'lines', field, lines: b.text.split('\n').map((text) => ({ kind: 'same', text })), argument: null }
      }
    })
    return { rows, against: null }
  }

  return { rows: [], against: null }
}

// ---- whose card it is -----------------------------------------------------

/**
 * The peer that holds approval `id`, read from the page's own: the owner
 * it already found (`kept`), else the node a card in the queue this node
 * mirrors names when that is not this node (`self`). '' for this node's
 * own card. An answered card leaves the queue while the page still follows
 * its run on the owner, so a peer once found is kept (#1612).
 */
export function approvalOwner(
  kept: string,
  waiting: readonly { id: string; node_id: string }[],
  id: string,
  self: string | undefined,
): string {
  if (kept) return kept
  const card = waiting.find((p) => p.id === id)
  return card && card.node_id !== self ? card.node_id : ''
}
