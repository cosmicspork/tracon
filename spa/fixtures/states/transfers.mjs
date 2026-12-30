// Transfers between nodes: TransferExport on a session, and TransferInbox
// (Import a session) on Sessions.

import { readFileSync } from 'node:fs'

const area = 'transfers'
/** The running session the transfer states open, by id as the node mints one: a
 *  name in the address would be resolved first. */
const RUN_ID = '019a3c5e-7f20-7a3b-8c1d-2e3f4a5b6c7d'

const baseline = JSON.parse(readFileSync(new URL('../api.json', import.meta.url), 'utf8'))
// The baseline's running session (`s-run`) under RUN_ID, in the list and on its page.
const runSession = { ...baseline['/api/sessions'].find((s) => s.id === 's-run'), id: RUN_ID }
const RUN_API = {
  'GET /api/sessions': [runSession, ...baseline['/api/sessions'].filter((s) => s.id !== 's-run')],
  [`GET /api/sessions/${RUN_ID}`]: { ...baseline['/api/sessions/*'], session: { ...baseline['/api/sessions/*'].session, id: RUN_ID } },
  [`GET /api/sessions/${RUN_ID}/links`]: baseline['/api/sessions/s-run/links'],
}

const noDraft = { text: '', updated_ms: null }

const openTransferExport = async (page) => {
  const details = page.locator('details.transfer')
  await details.locator('summary').click()
  await details.scrollIntoViewIfNeeded()
}
const openTransferInbox = async (page) => {
  await page.locator('.phead').getByRole('button', { name: 'Import a session' }).click()
  await page.locator('section.inbox').waitFor()
  await page.waitForTimeout(200)
}

const transfers = [
  {
    id: 'tr-01J9ZB3K',
    candidate_id: 'cand-01J9ZA7Q4M2X-rate-limits',
    channel: 'personal',
    origin_node: '4b8e2d90c1f6a35720e9d4b8a1c5f3e7d0b6a2c8e4f1d7b3a9c5e0f2d8b4a6c1',
    target_node: null,
    created_ms: -1800000,
    files: 214,
    documents: 2,
    memories: 3,
    note: 'Limits are wired for /v1/*; /admin/* still needs a bucket. Tests for the 429 body are missing.',
    import_state: null,
    session_id: null,
  },
  {
    id: 'tr-01J9Y0PD',
    candidate_id: 'cand-01J9XZ55Q0DD-docs-search',
    channel: 'personal',
    origin_node: '4b8e2d90c1f6a35720e9d4b8a1c5f3e7d0b6a2c8e4f1d7b3a9c5e0f2d8b4a6c1',
    target_node: '9f31c6a870d24b5e8c1f0a6d3e7b2905a4c8d1e6f0b3a7c2d5e8f1a4b7c0d3e6',
    created_ms: -86400000,
    files: 88,
    documents: 1,
    memories: 0,
    note: '',
    import_state: 'imported',
    session_id: 's-0192f9c2-4a1b-7d3e-8c5f-1e2d3c4b5a69',
  },
  {
    id: 'tr-01J9X1RV',
    candidate_id: 'cand-01J9X0CC71AB-mesh-backoff',
    channel: 'work',
    origin_node: 'c3d9e1f27a8b4c5d6e0f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d',
    target_node: null,
    created_ms: -86400000 * 2,
    files: 41,
    documents: 0,
    memories: 1,
    note: '',
    import_state: 'preparing',
    session_id: null,
  },
  {
    id: 'tr-01J9W8KE',
    candidate_id: 'cand-01J9W7ZZ09QT-a-candidate-id-that-is-much-longer-than-the-others-because-an-agent-named-it',
    channel: 'personal',
    origin_node: '4b8e2d90c1f6a35720e9d4b8a1c5f3e7d0b6a2c8e4f1d7b3a9c5e0f2d8b4a6c1',
    target_node: null,
    created_ms: -86400000 * 3,
    files: 12,
    documents: 4,
    memories: 7,
    note: 'Retry once the work-pod has the toolchain image; the first import ran out of disk while preparing the workspace and nothing was started.',
    import_state: 'failed',
    session_id: null,
  },
]

// What the Settings page reads before its maintenance section settles; only
// here so the transfer inbox renders on a page without missing fixtures.
const settingsSupport = {
  '/api/config': {
    node_name: 'laptop',
    harness: { id: 'claude', version: '2.5.0', tools: [] },
    session: { budget_tokens: 2000000, permission_timeout_secs: 600, default_channel: 'personal' },
    review: { max_diff_lines: 4000, max_files: 120 },
    gateway: { allow_hosts: [] },
    publish: { gh: '', glab: '', git: '' },
    external: { enabled: true },
    providers: {},
    readonly: { hub_url: 'https://hub.example.net', runtime: 'podman', config_path: '/home/op/.config/tracon/node.toml' },
    running: { harness_id: 'claude', harness_version: '2.5.0', node_name: 'laptop' },
  },
  '/api/authority/grants': { policy: { version: 12, rules: [], trusted: true }, grants: [] },
  '/api/admin/access': { authenticated: false, token_configured: true, local: true },
}

export default [
  {
    id: 'transfer-export',
    area,
    route: `/sessions/${RUN_ID}`,
    title: 'Continue on another node, filled in',
    note: 'TransferExport under "Move or fork" on a session page, Move chosen: candidate id, destination select, memory IDs, handoff note, every input in the interface\'s own styling.',
    api: { ...RUN_API, '/api/sessions/*/draft': noDraft },
    full: false,
    act: async (page) => {
      await openTransferExport(page)
      const d = page.locator('details.transfer')
      await d.getByPlaceholder('Immutable candidate ID').fill('cand-01J9ZA7Q4M2X-rate-limits')
      await d.locator('select').selectOption({ index: 1 })
      await d.getByPlaceholder('Memory IDs').fill('mem-01J9Z8, mem-01J9ZQ')
      await d.getByPlaceholder('What the next session should know').fill('Limits are wired for /v1/*; /admin/* still needs a bucket.')
      await d.evaluate((el) => el.scrollIntoView({ block: 'start' }))
    },
  },
  {
    id: 'transfer-export-failed',
    area,
    route: `/sessions/${RUN_ID}`,
    title: 'Continue on another node, refused',
    note: 'The refusal reads as an error, in crit red.',
    api: {
      ...RUN_API,
      '/api/sessions/*/draft': noDraft,
      'POST /api/transfers': {
        status: 500,
        body: { error: { code: 500, message: 'selected memory mem-gone is not an active memory on the candidate channel' } },
      },
    },
    full: false,
    act: async (page) => {
      await openTransferExport(page)
      const d = page.locator('details.transfer')
      await d.getByPlaceholder('Immutable candidate ID').fill('cand-01J9ZA7Q4M2X-rate-limits')
      await d.getByPlaceholder('Memory IDs').fill('mem-gone')
      await d.getByRole('button', { name: 'Download signed package' }).click()
      await page.waitForTimeout(300)
      await d.evaluate((el) => el.scrollIntoView({ block: 'start' }))
    },
  },
  {
    id: 'transfer-inbox',
    area,
    route: '/sessions',
    title: 'Import a session, staged packages in every state',
    note: 'Fresh, imported, outcome unknown, failed-with-retry; a long candidate id and note.',
    api: { ...settingsSupport, '/api/transfers': { transfers } },
    full: false,
    act: openTransferInbox,
  },
  {
    id: 'transfer-inbox-empty',
    area,
    route: '/sessions',
    title: 'Import a session, nothing staged',
    api: { ...settingsSupport, '/api/transfers': { transfers: [] } },
    full: false,
    act: openTransferInbox,
  },
  {
    id: 'transfer-inbox-error',
    area,
    route: '/sessions',
    title: 'Import a session, list failed',
    note: 'The node\'s error under the import form in crit red, with no empty-state copy beside it.',
    api: { ...settingsSupport, '/api/transfers': { status: 500, body: { error: { code: 500, message: 'transfer inbox is unreadable: permission denied' } } } },
    full: false,
    act: openTransferInbox,
  },
]
