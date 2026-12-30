// Plugin approval pages as the three plugins on the node actually raise them:
// a jira-review update whose preview is the plugin's diff, a sql-review write
// with its rows preview, and a card hoja raised itself (approval/request).

const NODE = 'node-laptop'
const SESSION = 'ses-0199f1c2-7a3e-7d1b-9c4f-2e8a6b0d1f35'

const ID = {
  update: '0199f2e1-1a2b-7c3d-8e4f-5a6b7c8d9e01',
  sql: '0199f2e2-2b3c-7d4e-9f50-6b7c8d9e0f12',
  card: '0199f2e3-3c4d-7e5f-a061-7c8d9e0f1a23',
  server: '0199f2e4-4d5e-7f60-b172-8d9e0f1a2b34',
}

const sorted = (o) => Object.fromEntries(Object.entries(o).sort(([a], [b]) => a.localeCompare(b)))

function approval(id, tool, args, extra = {}) {
  const a = sorted(args)
  return {
    approval: {
      id,
      channel: 'personal',
      session_id: null,
      node_id: NODE,
      lane: 'external',
      tool,
      arguments: JSON.stringify(a),
      request_key: `${tool}:${id.slice(-6)}`,
      title: `${tool} ${JSON.stringify(a)}`,
      state: 'pending',
      answer_option_id: null,
      reason: null,
      operator_note: null,
      claimed_ms: -2000,
      created_ms: -190000,
      decided_ms: null,
      finished_ms: null,
      expires_ms: 1610000,
      edited_arguments: null,
      result: null,
    },
    arguments: a,
    edited_arguments: null,
    result: null,
    input_schema: null,
    format: 'markdown',
    prose_fields: [],
    locked_fields: ['key', 'project', 'repo', 'number', 'iid'],
    lane: 'external',
    claimed_before_ms: null,
    options: [
      { option_id: 'allow', name: 'Allow', kind: 'allow_once' },
      { option_id: 'reject', name: 'Reject', kind: 'reject_once' },
      { option_id: 'changes', name: 'Request changes', kind: 'request_changes' },
    ],
    ...extra,
  }
}

// ---- jira-review__update: a description rewrite --------------------------

const before = `h2. Context
The nightly export job writes one CSV per tenant into the shared bucket and the reporting service picks them up at 06:00 UTC; when a tenant has more than about two hundred thousand rows the export runs past the pickup window and the report for that tenant is a day stale.

h2. Acceptance
* Exports for every tenant finish before 05:30 UTC.
* A tenant whose export is late is named in the morning alert.`

const after = `h2. Context
The nightly export job writes one CSV per tenant into the shared bucket and the reporting service picks them up at 06:00 UTC; when a tenant has more than about two hundred thousand rows the export runs past the pickup window and the report for that tenant is a day stale, which finance noticed on the 14th and 21st.

h2. Acceptance
* Exports for every tenant finish before 05:30 UTC, measured over a full week including month end.
* A tenant whose export is late is named in the morning alert, with how late it was.
* The export streams rows instead of building the file in memory.`

const summaryBefore = 'Nightly export misses pickup for large tenants'
const summaryAfter = 'Stream the nightly export so large tenants make the 06:00 pickup'

const ind = (s) => s.split('\n')
const diffBody = [
  'against WRK-2210 as updated 2026-11-30T14:02:11.000+0000',
  '',
  'summary:',
  `  - ${summaryBefore}`,
  `  + ${summaryAfter}`,
  'description:',
  `    h2. Context`,
  `  - ${ind(before)[1]}`,
  `  + ${ind(after)[1]}`,
  '    ',
  '    h2. Acceptance',
  `  - ${ind(before)[4]}`,
  `  - ${ind(before)[5]}`,
  `  + ${ind(after)[4]}`,
  `  + ${ind(after)[5]}`,
  `  + ${ind(after)[6]}`,
  'labels:',
  '  + reporting',
  '',
].join('\n')

const toMd = (w) =>
  w
    .replace(/^h2\. /gm, '## ')
    .replace(/^\* /gm, '- ')

const updateSchema = {
  type: 'object',
  properties: {
    key: { type: 'string', description: 'Issue key, e.g. WRK-123.' },
    summary: { type: 'string' },
    description: { type: 'string', description: 'Jira wiki markup, or Markdown with format markdown.', 'x-tracon-format': 'jira_wiki' },
    add_labels: { type: 'array', items: { type: 'string' }, description: 'Labels to add, keeping the rest.' },
  },
  required: ['key'],
}

const update = approval(
  ID.update,
  'jira-review__update',
  { key: 'WRK-2210', summary: summaryAfter, description: after, add_labels: ['reporting'] },
  {
    input_schema: sorted(updateSchema),
    prose_fields: ['description'],
    plugin_format: 'jira_wiki',
    rendered: { description: toMd(after) },
    rendered_items: null,
    plugin: {
      name: 'jira-review',
      version: '0.4.0',
      tool: 'update',
      hint: 'write',
      consequential: false,
      grant_target: null,
      egress: ['*.atlassian.net:443'],
      credentials: [{ name: 'jira', lend: 'always', bindings: ['jira'] }],
    },
    preview: {
      status: 'shown',
      previewable: true,
      summary: 'update WRK-2210 on acme.atlassian.net',
      body: '```diff\n' + diffBody + '```\n',
      token_sha256: '1c3e5f7a9b2d4c6e8f0a1b3c5d7e9f1a2b4c6d8e0f2a4b6c8d0e2f4a6b8c0d1e',
    },
  },
)

// ---- sql-review__write: an UPDATE with its rows ---------------------------

const statement = `UPDATE invoice
   SET status = 'void', voided_reason = :reason
 WHERE vendor_id = :vendor AND status = 'draft' AND issued_on < DATE '2026-11-01'`

const sqlPreview = `\`\`\`sql
${statement}
\`\`\`

With \`:reason\` = \`duplicate import\`, \`:vendor\` = \`418\`.

**3 row(s) would change.** They are shown as they are now, read on the read-only account; the statement has not run. It is refused as stale if they change before it commits.

Rows now:

| id | vendor_id | status | issued_on | total |
|---|---|---|---|---|
| 90211 | 418 | draft | 2026-10-03 | 1240.00 |
| 90212 | 418 | draft | 2026-10-03 | 1240.00 |
| 90377 | 418 | draft | 2026-10-17 | 86.50 |
`

const sql = approval(
  ID.sql,
  'sql-review__write',
  { sql: statement, params: { reason: 'duplicate import', vendor: 418 }, profile: 'books' },
  {
    input_schema: sorted({
      type: 'object',
      properties: {
        sql: { type: 'string', description: 'One statement.' },
        params: { type: 'object', description: 'Named parameters.' },
        profile: { type: 'string', description: 'Which database.' },
      },
      required: ['sql'],
    }),
    plugin: {
      name: 'sql-review',
      version: '0.3.1',
      tool: 'write',
      hint: 'write',
      consequential: false,
      grant_target: null,
      egress: [],
      credentials: [{ name: 'sql-write-books', lend: 'approved', bindings: ['sql-write-books'] }],
    },
    preview: {
      status: 'shown',
      previewable: true,
      summary: 'write on books: 3 rows',
      body: sqlPreview,
      token_sha256: '2d4f6a8c0e1b3d5f7a9c1e3b5d7f9a1c3e5b7d9f1a3c5e7b9d1f3a5c7e9b1d3f',
    },
  },
)

// ---- plugin_card: what hoja raised on 2026-11-25 ---------------------------

const card = approval(
  ID.card,
  'plugin_card',
  {
    plugin: 'hoja',
    version: '0.5.0',
    title: 'Create a project in resume',
    summary: '**external** asks to create a project in resume.',
    requested_for: { harness: 'external', kind: 'agent', session: null },
    content: [
      {
        format: 'table',
        rows: [
          { key: 'Name', value: 'cuenta' },
          { key: 'Url', value: 'github.com/cosmicspork/cuenta' },
          { key: 'Stack', value: 'Python' },
          { key: 'Role', value: 'sole_author' },
          { key: 'Context', value: 'personal' },
          { key: 'Status', value: 'maintained' },
          { key: 'Start', value: '2026-06' },
          {
            key: 'Source',
            value:
              'Story card 11: invoice PDFs to normalized line-item JSONL; 8 commits, Jun 5 - Oct 3, 2026 (README; git log). GitHub: public.',
          },
        ],
      },
    ],
  },
  { lane: null },
)
card.approval.title = 'hoja: Create a project in resume'
card.approval.lane = null

const editCard = approval(
  ID.card,
  'plugin_card',
  {
    plugin: 'hoja',
    version: '0.5.0',
    title: 'Edit a project record',
    summary: '**external** asks to edit a project record.\n\n> Tightened the summary to one line.',
    requested_for: { harness: 'external', kind: 'agent', session: null },
    content: [
      {
        format: 'word_diff',
        title: 'Summary',
        before:
          'Local invoice parser that turns vendor PDFs into normalized line-item JSONL, used by the ledger as a library with its own vendor definitions.',
        after: 'Invoice PDFs to normalized line-item JSONL; the ledger runs it as a library.',
      },
    ],
  },
  { lane: null },
)
editCard.approval.title = 'hoja: Edit a project record'
editCard.approval.lane = null

// ---- share__doc_edit: an MCP server whose entry says `preview = true` ------

const serverEdit = approval(
  ID.server,
  'share__doc_edit',
  { slug: 'runbook-backups', edits: [{ old: 'every night', new: 'every hour' }], title: 'Backups, hourly' },
  {
    input_schema: sorted({
      type: 'object',
      properties: {
        slug: { type: 'string', description: 'Which document.' },
        title: { type: 'string', description: 'A new title.' },
        edits: { type: 'array', items: { type: 'object' }, description: 'Replacements.' },
      },
      required: ['slug', 'edits'],
    }),
    plugin: null,
    server: { name: 'share', tool: 'doc_edit' },
    preview: {
      status: 'shown',
      previewable: true,
      summary: 'edit runbook-backups (revision 14)',
      body: '```diff\n- The database is backed up every night.\n+ The database is backed up every hour.\n```\n',
      changes: [
        { field: 'title', kind: 'text', before: 'Backups', after: 'Backups, hourly', argument: 'title' },
        {
          field: 'body',
          kind: 'prose',
          before: 'The database is backed up every night.\n\nRestore from the newest copy.',
          after: 'The database is backed up every hour.\n\nRestore from the newest copy.',
        },
      ],
      token_sha256: '3e5a7b9d1f2c4e6a8b0d2f4c6e8a0b1d3f5c7e9a1b3d5f7c9e1a3b5d7f9c1e2a',
    },
  },
)
serverEdit.approval.title = 'share: doc_edit · edit runbook-backups (revision 14)'

/** The same call when the server has no preview of it: Allow is held. */
const serverUnpreviewed = {
  ...serverEdit,
  approval: { ...serverEdit.approval, title: `share__doc_edit ${serverEdit.approval.arguments}` },
  preview: { status: 'refused', error: 'MCP server share did not answer tracon/preview within 15s' },
  allow_blocked:
    'share offered no preview of this call; allow without one by setting `preview = false` under `[[mcp_server]] name = "share"`',
}

const at = (id, body, { api = {}, ...rest }) => ({
  area: 'approvals',
  route: `/approvals/${id}`,
  api: {
    [`GET /api/approvals/${id}`]: body,
    [`POST /api/approvals/${id}/release`]: { status: 204, body: '' },
    ...api,
  },
  ...rest,
})

// The queue's rows for the approvals waiting from the same agent through the
// same plugin: what the stack strip above the head lists.
const asked = (id, tool, args, ago) => ({
  id: `perm-${id.slice(-6)}`,
  session_id: null,
  node_id: NODE,
  title: tool,
  kind: 'approval',
  raw_input: JSON.stringify({ tool, arguments: args, approval_id: id, lane: 'external' }),
  options: '[]',
  state: 'new',
  created_ms: -ago,
  expires_ms: 1610000,
})
const queue = (waiting) => ({ waiting, reviews: [], promotions: [], running: [], ended: [] })
const jiraStack = queue([
  asked('0199f2e1-0a2b-7c3d-8e4f-5a6b7c8d9e00', 'jira-review__update', { key: 'WRK-2207' }, 260000),
  asked(ID.update, 'jira-review__update', { key: 'WRK-2210' }, 190000),
  asked('0199f2e1-2a2b-7c3d-8e4f-5a6b7c8d9e02', 'jira-review__comment', { key: 'WRK-2210' }, 120000),
  asked('0199f2e1-3a2b-7c3d-8e4f-5a6b7c8d9e03', 'jira-review__update', { key: 'WRK-2214' }, 60000),
])

/** The owner's rendering of a text in its format, as POST …/render answers. */
const rendered = (req) => {
  const body = typeof req.body === 'string' ? JSON.parse(req.body) : req.body
  return { markdown: toMd(String(body?.text ?? '')) }
}

// The same update with the structured members a plugin can send beside its
// body (docs/reference/plugins.md, "Previews and formats").
const updateChanges = structuredClone(update)
updateChanges.preview = {
  ...update.preview,
  changes: [
    { field: 'summary', kind: 'text', before: summaryBefore, after: summaryAfter, argument: 'summary' },
    { field: 'description', kind: 'prose', before, after, format: 'jira_wiki', argument: 'description' },
    { field: 'labels', kind: 'set', before: ['export'], after: ['export', 'reporting'] },
  ],
}

const sqlTable = structuredClone(sql)
sqlTable.preview = {
  ...sql.preview,
  table: {
    columns: ['id', 'vendor_id', 'status', 'voided_reason', 'issued_on', 'total'],
    rows: [
      [90211, 418, 'draft', null, '2026-10-03', '1240.00'],
      [90212, 418, 'draft', null, '2026-10-03', '1240.00'],
      [90377, 418, 'draft', null, '2026-10-17', '86.50'],
    ],
    set: { status: { after: 'void' }, voided_reason: { after: 'duplicate import' } },
  },
}

const staleCard = structuredClone(editCard)
staleCard.arguments.summary =
  '**Stale** · **external** asks to edit a project record.\n\n> Tightened the summary to one line.'
staleCard.approval.arguments = JSON.stringify(staleCard.arguments)

/** Open the description's edit, change a line, and hold the edit's preview. */
async function editDescription(page) {
  await page.getByRole('button', { name: /edit/ }).nth(1).click()
  const box = page.getByLabel(/description, as/)
  await box.fill(after.replace(', with how late it was.', '.'))
  await page.waitForTimeout(700)
}

export default [
  at(ID.update, update, {
    id: 'approvals-plugin-jira-update',
    title: 'jira-review update: description rewrite with the plugin diff preview',
    note: 'The diff read back into one row per field: the summary as a word diff, the description once as prose with its changes marked, the labels as lines. Three others wait from the same agent and plugin, so the stack strip shows above the head.',
    api: {
      '/api/queue': jiraStack,
      [`POST /api/approvals/${ID.update}/render`]: rendered,
    },
  }),
  at(ID.update, update, {
    id: 'approvals-plugin-jira-editing',
    title: 'jira-review update: the description edited in place',
    note: 'The edit opens where the field sits, says what it changed against the agent’s text, and the plugin previews it: Allow waits.',
    api: {
      '/api/queue': jiraStack,
      [`POST /api/approvals/${ID.update}/render`]: rendered,
      [`POST /api/approvals/${ID.update}/preview`]: () => new Promise(() => {}),
    },
    act: editDescription,
  }),
  at(ID.update, updateChanges, {
    id: 'approvals-plugin-jira-changes',
    title: 'jira-review update: a preview with structured changes',
    api: { [`POST /api/approvals/${ID.update}/render`]: rendered },
    sizes: ['desktop'],
  }),
  at(ID.sql, sql, {
    id: 'approvals-plugin-sql-write',
    title: 'sql-review write: statement and rows preview',
  }),
  at(ID.sql, sqlTable, {
    id: 'approvals-plugin-sql-table',
    title: 'sql-review write: a preview with a structured table',
    note: 'Each changed column says its value after the statement, and each of its cells shows the change.',
    sizes: ['desktop'],
  }),
  at(ID.server, serverEdit, {
    id: 'approvals-server-preview',
    title: 'MCP server call: previewed by the server',
    note: 'Laid out as a plugin call is: the fields it changes, the title editable in place. The server is named, with no build and no plugin page to link.',
  }),
  at(ID.server, serverUnpreviewed, {
    id: 'approvals-server-no-preview',
    title: 'MCP server call: no preview, so Allow is held',
    sizes: ['desktop'],
  }),
  at(ID.card, card, {
    id: 'approvals-plugin-hoja-card',
    title: 'hoja card: record create, as raised on 2026-11-25',
  }),
  at(ID.card, editCard, {
    id: 'approvals-plugin-hoja-edit',
    title: 'hoja card: record edit as a word diff',
  }),
  at(ID.card, staleCard, {
    id: 'approvals-plugin-hoja-stale',
    title: 'hoja card: a record edit marked stale',
  }),
]
