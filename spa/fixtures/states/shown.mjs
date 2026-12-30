// Shown work opened full size (/shown/:channel/:slug): the isolated preview
// filling the window. The preview is a POST minting { url, expires_ms }. Shown
// work in place is on a review and a session (review.mjs, sessions.mjs).

const area = 'shown'
const SLUG = 'shown-0192f3a1-7c4e-7b9a-9d2e-5f8a1c3b6e04'

const pending = () => new Promise(() => {})

export default [
  {
    id: 'shown-preview',
    area,
    route: `/shown/personal/${SLUG}`,
    title: 'Full-window preview of shown work',
    full: false,
  },
  {
    id: 'shown-preview-old-address',
    area,
    route: `/docs/personal/${SLUG}/preview`,
    title: 'Full-window preview at its old address',
    note: 'The address shown work had under Documents opens the same page.',
    sizes: ['desktop'],
    full: false,
  },
  {
    id: 'shown-preview-long-slug',
    area,
    route: '/shown/personal/shown-quarterly-usage-report-generated-by-the-metrics-agent-with-a-long-slug-from-an-older-release',
    title: 'Full-window preview, long slug',
    note: 'The slug is cut with an ellipsis; Home stays whole.',
    full: false,
  },
  {
    id: 'shown-preview-loading',
    area,
    route: `/shown/personal/${SLUG}`,
    title: 'Full-window preview minting',
    note: '"Loading preview…" in the dim colour, not the failure one.',
    api: { [`POST /api/shown/personal/${SLUG}/preview`]: pending },
    full: false,
  },
  {
    id: 'shown-preview-error',
    area,
    route: `/shown/personal/${SLUG}`,
    title: 'Full-window preview the node refuses',
    api: { [`POST /api/shown/personal/${SLUG}/preview`]: { status: 404, body: { error: { code: 404, message: 'no such shown work' } } } },
    full: false,
  },
]
