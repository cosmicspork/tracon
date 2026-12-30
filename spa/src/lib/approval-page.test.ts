import { describe, expect, test } from 'bun:test'
import {
  approvalOwner,
  allowSentence,
  bodyParts,
  cardNote,
  cardStale,
  changeRows,
  cardWording,
  diffLines,
  diffSections,
  editSummary,
  headTitle,
  metaParts,
  nextInStack,
  parseChanges,
  parseTable,
  prevInStack,
  proseDiff,
  markedHtml,
  rowCount,
  sqlPieces,
  stackOf,
  trimSummary,
  viewOptions,
  withoutStatement,
} from './approval-page'
import { askedBy, pluginCard } from './plugin-card'
import { render } from './markdown'
import type { ApprovalDetails } from './approval'
import type { Permission } from './types'

const plugin = (over: Partial<NonNullable<ApprovalDetails['plugin']>> = {}): NonNullable<ApprovalDetails['plugin']> => ({
  name: 'jira-review',
  version: '0.4.0',
  tool: 'update',
  hint: 'write',
  consequential: false,
  egress: [],
  credentials: [{ name: 'jira', lend: 'always', bindings: ['jira'] }],
  ...over,
})

const details = (over: Partial<ApprovalDetails> = {}) =>
  ({
    approval: {
      id: 'approval-fragile-tern',
      channel: 'personal',
      session_id: null,
      lane: 'external',
      tool: 'jira-review__update',
      title: 'jira-review: update WRK-2210 · Stream the nightly export',
      created_ms: 0,
      expires_ms: 1,
    },
    lane: 'external',
    plugin: plugin(),
    options: [],
    ...over,
  }) as unknown as ApprovalDetails

const shown = (summary: string, token: string | null = 'abc') => ({
  status: 'shown' as const,
  previewable: true,
  summary,
  body: '',
  token_sha256: token,
})

describe('the preview members', () => {
  test('changes: text, prose and set read; anything malformed drops the whole member', () => {
    const ok = parseChanges([
      { field: 'summary', kind: 'text', before: 'a', after: 'b', argument: 'summary' },
      { field: 'description', kind: 'prose', format: 'jira_wiki', before: null, after: 'x' },
      { field: 'labels', kind: 'set', before: ['a'], after: ['a', 'b'] },
    ])
    expect(ok?.map((c) => c.kind)).toEqual(['text', 'prose', 'set'])
    expect(ok?.[0]).toMatchObject({ argument: 'summary' })
    expect(ok?.[1]).toMatchObject({ format: 'jira_wiki', before: null })
    expect(parseChanges([{ field: 'x', kind: 'html', before: 'a', after: 'b' }])).toBeNull()
    expect(parseChanges([{ field: 'labels', kind: 'set', before: [], after: 'b' }])).toBeNull()
    expect(parseChanges([{ field: '', kind: 'text', before: 'a', after: 'b' }])).toBeNull()
    expect(parseChanges([])).toBeNull()
    expect(parseChanges(undefined)).toBeNull()
  })

  test('table: rows one value per column, and set naming its columns', () => {
    const t = parseTable({
      columns: ['id', 'status', 'total'],
      rows: [['1', 'draft', null]],
      set: { status: { after: 'void' }, total: { expression: 'total * 1.1' } },
    })
    expect(t?.rows).toEqual([['1', 'draft', null]])
    expect(t?.set.total).toEqual({ expression: 'total * 1.1' })
    expect(parseTable({ columns: ['id'], rows: [['1', '2']] })).toBeNull()
    expect(parseTable({ columns: ['id'], rows: [['1']], set: { status: { after: 'x' } } })).toBeNull()
    expect(parseTable({ columns: ['id'], rows: [[{}]] })).toBeNull()
    expect(parseTable({ columns: ['id'], rows: [['1']] })?.set).toEqual({})
  })
})

describe('the title in words', () => {
  test('a jira update: the key as the subject and the new summary as the words', () => {
    const t = headTitle(details({ preview: shown('update WRK-2210 on acme.atlassian.net') }), { key: 'WRK-2210', summary: 'Stream the export' }, null, null)
    expect(t).toEqual({ subject: 'WRK-2210', text: 'Stream the export' })
  })

  test("a summary change in the preview's changes wins", () => {
    const changes = parseChanges([{ field: 'summary', kind: 'text', before: 'a', after: 'From the preview' }])
    expect(headTitle(details(), { key: 'WRK-1', summary: 'args' }, null, changes).text).toBe('From the preview')
  })

  test("otherwise the preview's summary without the tool, target and site the head already says", () => {
    expect(trimSummary('update WRK-12 on acme.atlassian.net', 'update', 'WRK-12')).toBe('')
    expect(trimSummary('write on books: 3 rows', 'write', 'books')).toBe('3 rows')
    const sql = details({ plugin: plugin({ name: 'sql-review', tool: 'write' }), preview: shown('write on books: 3 rows') })
    expect(headTitle(sql, { profile: 'books', sql: 'UPDATE t' }, null, null)).toEqual({ subject: 'books', text: 'UPDATE t · 3 rows' })
  })

  test("before a preview, the node's bounded first line; never JSON", () => {
    const t = headTitle(details({ plugin: plugin({ tool: 'comment' }) }), { key: 'WRK-2210' }, null, null)
    expect(t.text).toBe('Stream the nightly export')
    const json = details({ plugin: plugin({ tool: 'comment' }) })
    json.approval.title = 'jira-review__comment {"key":"WRK-1"}'
    expect(headTitle(json, { key: 'WRK-1' }, null, null).text).not.toContain('{')
  })

  test("a card a plugin raised: the card's title", () => {
    const card = pluginCard('plugin_card', { plugin: 'hoja', title: 'Add the project cuenta to resume', content: [] })
    expect(headTitle(details({ plugin: null }), {}, card, null)).toEqual({ subject: null, text: 'Add the project cuenta to resume' })
  })
})

describe('the meta line and who asked', () => {
  test('an external agent reads "external" once', () => {
    const card = pluginCard('plugin_card', { plugin: 'hoja', version: '0.5.0', requested_for: { harness: 'external', session: null } })!
    expect(askedBy(card)).toBe('plugin hoja 0.5.0, for external')
    expect(metaParts(details({ plugin: null }), card)).toEqual(['hoja 0.5.0', 'raised by the plugin', 'external', 'personal'])
    expect(metaParts(details(), null)).toEqual(['jira-review 0.4.0', 'update', 'external', 'personal'])
    const server = details({ plugin: null, server: { name: 'share', tool: 'doc_edit' } })
    expect(metaParts(server, null)).toEqual(['MCP server share', 'doc_edit', 'external', 'personal'])
  })

  test('an agent that is not the external door still says it came from outside', () => {
    const card = pluginCard('plugin_card', { plugin: 'hoja', requested_for: { harness: 'codex', session: null } })!
    expect(askedBy(card)).toBe('plugin hoja, for codex (external)')
  })
})

describe('what Allow does', () => {
  const text = (w: { text: string }[]) => w.map((p) => p.text).join('')

  test('a plugin call: the target, the site, the credential, and the stale clause only with a token', () => {
    const d = details({ preview: shown('update WRK-2210 on acme.atlassian.net') })
    expect(text(allowSentence(d, { key: 'WRK-2210' }, null, false))).toBe(
      'Allowing writes these changes to WRK-2210 on acme.atlassian.net with your jira credential. If WRK-2210 changed after the agent read it, nothing is written.',
    )
    const bold = allowSentence(d, { key: 'WRK-2210' }, null, false).filter((p) => p.bold).map((p) => p.text)
    expect(bold).toEqual(['WRK-2210', 'jira'])
    const noToken = details({ preview: shown('update WRK-2210 on acme.atlassian.net', null) })
    expect(text(allowSentence(noToken, { key: 'WRK-2210' }, null, false))).not.toContain('changed after')
    const server = { ...d, plugin: null, server: { name: 'share', tool: 'doc_edit' } }
    expect(text(allowSentence(server, {}, null, false))).toBe('Allowing makes this call to share. If what it changes moves first, it is refused.')
  })

  test('a card: tells the plugin, in its own words, and runs nothing on the node', () => {
    const card = pluginCard('plugin_card', { plugin: 'hoja', summary: '**external** asks to create a project in resume.' })!
    expect(cardWording(card)).toBe('create a project in resume')
    expect(text(allowSentence(details({ plugin: null }), {}, card, false))).toBe(
      'Allowing tells hoja to create a project in resume. Nothing runs on the node.',
    )
    const plain = pluginCard('plugin_card', { plugin: 'hoja', summary: 'A record.' })!
    expect(text(allowSentence(details({ plugin: null }), {}, plain, false))).toBe('Allowing tells hoja to go ahead. Nothing runs on the node.')
    expect(text(allowSentence(details({ plugin: null }), {}, card, false))).not.toContain('runs it')
  })

  test('a grant grants, and a built-in tool runs', () => {
    expect(text(allowSentence(details({ plugin: null }), {}, null, true))).toBe('Allowing grants it.')
    expect(text(allowSentence(details({ plugin: null }), {}, null, false))).toBe('Allowing runs it.')
  })

  test('a statement: the write account, lent for this call only', () => {
    const d = details({
      plugin: plugin({ name: 'sql-review', tool: 'write', credentials: [{ name: 'sql-write-books', lend: 'approved', bindings: ['sql-write-books'] }] }),
      preview: shown('write on books: 3 rows'),
    })
    expect(text(allowSentence(d, { profile: 'books', sql: 'UPDATE t' }, null, false))).toBe(
      'Allowing runs this one statement with the books write account, which is lent for this call only. If any of the rows below change first, it is refused and nothing is written.',
    )
  })
})

describe('cards a plugin raised', () => {
  test("the agent's note is the summary's quote", () => {
    const card = pluginCard('plugin_card', { plugin: 'hoja', summary: '**external** asks to edit.\n\n> Tightened the summary to one line.' })!
    expect(cardNote(card)).toBe('Tightened the summary to one line.')
    expect(cardNote(pluginCard('plugin_card', { plugin: 'hoja', summary: 'no note' })!)).toBeNull()
  })

  test('stale is the summary saying so in bold', () => {
    expect(cardStale(pluginCard('plugin_card', { plugin: 'hoja', summary: '**Stale**: the record changed.' }))).toBe(true)
    expect(cardStale(pluginCard('plugin_card', { plugin: 'hoja', summary: 'Not stale at all.' }))).toBe(false)
    expect(cardStale(null)).toBe(false)
  })
})

describe('the diff body fallback', () => {
  test('a fenced diff is lifted out of the Markdown, its lines marked even when indented', () => {
    const parts = bodyParts('Intro\n\n```diff\nsummary:\n  - old\n  + new\n    same\n```\n\nAfter.\n')
    expect(parts.map((p) => p.kind)).toEqual(['markdown', 'diff', 'markdown'])
    const diff = parts[1]
    expect(diff.kind === 'diff' && diff.lines).toEqual([
      { kind: 'head', text: 'summary' },
      { kind: 'del', text: 'old' },
      { kind: 'add', text: 'new' },
      { kind: 'same', text: 'same' },
    ])
  })

  test('a body with no diff is Markdown alone', () => {
    expect(bodyParts('**3 rows**')).toEqual([{ kind: 'markdown', text: '**3 rows**' }])
    expect(diffLines('+a\n-b')).toEqual([
      { kind: 'add', text: 'a' },
      { kind: 'del', text: 'b' },
    ])
  })

  test("a statement's body without the statement, and the rows it says it changes", () => {
    const body = "```sql\nUPDATE t\n```\n\nWith `:a` = `1`.\n\n**3 row(s) would change.** Rows now:\n\n| id |\n|---|\n| 1 |\n"
    expect(withoutStatement(body)).not.toContain('UPDATE')
    expect(withoutStatement(body)).not.toContain('With `:a`')
    expect(withoutStatement(body)).toContain('| id |')
    expect(rowCount(body)).toBe(3)
    expect(rowCount('nothing')).toBeNull()
  })
})

test("a statement's parameters are shown in place beside their names", () => {
  expect(sqlPieces('SET a = :reason WHERE v = :vendor AND x = :other', { reason: 'dup', vendor: 418 })).toEqual([
    { kind: 'sql', text: 'SET a = ' },
    { kind: 'param', name: 'reason', value: "'dup'" },
    { kind: 'sql', text: ' WHERE v = ' },
    { kind: 'param', name: 'vendor', value: '418' },
    { kind: 'sql', text: ' AND x = :other' },
  ])
  expect(sqlPieces("SELECT '::text'", {})).toEqual([{ kind: 'sql', text: "SELECT '::text'" }])
})

describe('the stack', () => {
  const row = (id: string, tool: string, args: Record<string, unknown>, created: number, lane: string | null = 'external', session: string | null = null) =>
    ({
      id,
      session_id: session,
      node_id: 'n',
      title: '',
      kind: null,
      raw_input: JSON.stringify({ tool, arguments: args, approval_id: id, lane }),
      options: '[]',
      state: 'new',
      created_ms: created,
      expires_ms: 0,
    }) as Permission

  const current = { id: 'b', tool: 'jira-review__update', args: { key: 'WRK-2' }, session_id: null, lane: 'external', created_ms: 2 }

  test('the same agent and plugin, oldest first, with this one marked; others left out', () => {
    const waiting = [
      row('c', 'jira-review__transition', { key: 'WRK-3' }, 3),
      row('a', 'jira-review__update', { key: 'WRK-1' }, 1),
      row('x', 'sql-review__write', { profile: 'books' }, 0),
      row('y', 'jira-review__update', { key: 'WRK-9' }, 0, null, 'ses-1'),
      row('b', 'jira-review__update', { key: 'WRK-2' }, 2),
    ]
    const s = stackOf(waiting, current)!
    expect(s.items.map((i) => i.id)).toEqual(['a', 'b', 'c'])
    expect(s.items.map((i) => `${i.target} ${i.tool}`)).toEqual(['WRK-1 update', 'WRK-2 update', 'WRK-3 transition'])
    expect(s.index).toBe(1)
    expect(s.agent).toBe('external')
    expect(s.plugin).toBe('jira-review')
    expect(nextInStack(s)).toBe('c')
    expect(prevInStack(s)).toBe('a')
  })

  test('alone, or not a plugin call, there is no stack', () => {
    expect(stackOf([row('b', 'jira-review__update', { key: 'WRK-2' }, 2)], current)).toBeNull()
    expect(stackOf([row('a', 'doc_write', {}, 1)], { ...current, tool: 'doc_write' })).toBeNull()
    expect(nextInStack(null)).toBeNull()
  })

  test("cards a plugin raised stack by the plugin in their arguments", () => {
    const card = { id: 'k2', tool: 'plugin_card', args: { plugin: 'hoja', title: 'Add mesa' }, session_id: null, lane: 'external', created_ms: 5 }
    const s = stackOf([row('k1', 'plugin_card', { plugin: 'hoja', title: 'Add cuenta' }, 4)], card)!
    expect(s.items.map((i) => i.target)).toEqual(['Add cuenta', 'Add mesa'])
  })
})

test("an edit in place says what it did to the agent's text", () => {
  expect(editSummary('a\nb\nc', 'a\nb').words).toBe('you removed one line')
  expect(editSummary('a\nb\nc', 'a\nb').removed).toEqual(['c'])
  expect(editSummary('a', 'a\nb\nc').words).toBe('you added 2 lines')
  expect(editSummary('a', 'a').words).toBe('no change from the agent’s text')
})

test('the view toggle offers the source only for a format other than Markdown, and two views on a phone', () => {
  expect(viewOptions(['jira_wiki', undefined], false).map((o) => o.label)).toEqual(['changes', 'as it will read', 'wiki source'])
  expect(viewOptions(['markdown'], false).map((o) => o.value)).toEqual(['changes', 'result'])
  expect(viewOptions(['jira_wiki'], true).map((o) => o.label)).toEqual(['changes', 'result'])
})

test('prose is diffed by line, then by word, and rendered once with its marks', () => {
  const before = '## Context\nThe export is a day stale.\n\n- Finish before 05:30.'
  const after = '## Context\nThe export is a day stale, which finance noticed.\n\n- Finish before 05:30.\n- Stream rows.'
  const d = proseDiff(before, after)
  expect(d.removed).toBeLessThanOrEqual(1)
  expect(d.added).toBeGreaterThan(3)
  const html = markedHtml(render(d.markdown))
  expect(html).toContain('<ins>')
  expect(html).toContain('<li><ins>Stream rows.</ins></li>')
  expect(proseDiff('a b c', 'a c').removed).toBe(1)
})

test("a plugin's diff read back into fields, each with its text before and after", () => {
  const lines = diffLines('against WRK-1\n\nsummary:\n  - old\n  + new\ndescription:\n    h2. Context\n  - a\n  + b\n  + c\nlabels:\n  + reporting')
  const s = diffSections(lines)
  expect(s.map((x) => x.field)).toEqual([null, 'summary', 'description', 'labels'])
  expect(s[0].after).toBe('against WRK-1\n')
  expect(s[1]).toMatchObject({ before: 'old', after: 'new' })
  expect(s[2]).toMatchObject({ before: 'h2. Context\na', after: 'h2. Context\nb\nc' })
  expect(s[3]).toMatchObject({ before: '', after: 'reporting' })
})

describe('the changes section rows', () => {
  const base = {
    changes: null,
    body: null,
    card: null,
    original: {} as Record<string, unknown>,
    current: {} as Record<string, unknown>,
    editable: new Set<string>(),
    prose: [] as string[],
    format: null,
    md: (t: string) => t,
  }

  test("a plugin's diff becomes one row per field, prose once and editable", () => {
    const body =
      '```diff\nagainst WRK-1 as updated 2026-11-30\n\nsummary:\n  - Old title\n  + New title\ndescription:\n    keep\n  - old line\n  + new line\nlabels:\n  + reporting\n```\n'
    const args = { key: 'WRK-1', summary: 'New title', description: 'keep\nnew line', add_labels: ['reporting'] }
    const { rows, against } = changeRows({
      ...base,
      body,
      original: args,
      current: { ...args, description: 'keep\nmy line' },
      editable: new Set(['summary', 'description']),
      prose: ['description'],
      format: 'jira_wiki',
      md: (t) => `md:${t}`,
    })
    expect(against).toBe('WRK-1 as updated 2026-11-30')
    expect(rows.map((r) => [r.kind, r.field])).toEqual([
      ['text', 'summary'],
      ['prose', 'description'],
      ['lines', 'labels'],
    ])
    expect(rows[0]).toMatchObject({ before: 'Old title', after: 'New title', argument: 'summary' })
    expect(rows[1]).toMatchObject({ beforeMd: 'md:keep\nold line', afterMd: 'md:keep\nmy line', argument: 'description' })
    expect(rows[2]).toMatchObject({ argument: null })
  })

  test("a preview's changes are taken as they are, with the operator's edit as the after", () => {
    const { rows } = changeRows({
      ...base,
      changes: [
        { field: 'summary', kind: 'text', before: 'a', after: 'b', argument: 'summary' },
        { field: 'labels', kind: 'set', before: ['x'], after: ['x', 'y'] },
      ],
      original: { summary: 'b' },
      current: { summary: 'c' },
      editable: new Set(['summary']),
    })
    expect(rows).toEqual([
      { kind: 'text', field: 'summary', before: 'a', after: 'c', argument: 'summary' },
      { kind: 'set', field: 'labels', before: ['x'], after: ['x', 'y'], argument: null },
    ])
  })

  test("a card's blocks are its rows, none editable", () => {
    const card = pluginCard('plugin_card', {
      plugin: 'hoja',
      title: 'Edit',
      content: [
        { format: 'table', rows: [{ key: 'Name', value: 'cuenta' }] },
        { format: 'word_diff', title: 'summary', before: 'a b', after: 'a c' },
      ],
    })
    const { rows } = changeRows({ ...base, card })
    expect(rows.map((r) => r.kind)).toEqual(['kv', 'text'])
    expect(rows[1]).toMatchObject({ field: 'summary', argument: null })
  })
})

test('with no preview, the rows are the call as it will be sent', () => {
  const args = { project: 'WRK', summary: 'Add export', description: 'h2. Why', labels: ['a'], priority: null }
  const { rows } = changeRows({
    changes: null,
    body: null,
    card: null,
    original: args,
    current: args,
    editable: new Set(['summary', 'description']),
    prose: ['description'],
    format: 'jira_wiki',
    md: () => null,
    asked: true,
  })
  expect(rows.map((r) => [r.kind, r.field, 'argument' in r ? r.argument : null])).toEqual([
    ['text', 'project', null],
    ['text', 'summary', 'summary'],
    ['prose', 'description', 'description'],
    ['set', 'labels', null],
  ])
})

describe('whose card it is', () => {
  const peerCard = { id: 'a1', node_id: 'homelab' }

  test("a mirrored peer's card is read from that peer, and this node's own from here", () => {
    expect(approvalOwner('', [peerCard], 'a1', 'bazzite')).toBe('homelab')
    expect(approvalOwner('', [{ id: 'a1', node_id: 'bazzite' }], 'a1', 'bazzite')).toBe('')
    expect(approvalOwner('', [], 'a1', 'bazzite')).toBe('')
  })

  // #1612: Allow, then the refetch drops the answered card from the queue;
  // the page's next read still goes to the owner, not to this node.
  test('the owner found for an approval is kept once its card leaves the queue', () => {
    let owner = approvalOwner('', [peerCard], 'a1', 'bazzite')
    owner = approvalOwner(owner, [], 'a1', 'bazzite')
    expect(owner).toBe('homelab')
  })
})
