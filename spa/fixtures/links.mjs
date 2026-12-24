// The links routes (`/api/sessions/:id/links`, `/api/work/:id/links`) answer
// recorded state only: the task, its plan, the sessions, their reviews and
// requests, and the branch. The fixture states describe the work the way
// they always have (attempts, reviews, workspace); this turns that into the
// links answer the node would give. A failure (`{ status, body }`) passes
// through as it is.

/** The plan's session: the latest plan attempt, or, for a plan an older
 *  release wrote, none and the document's slug. */
function planOf(c) {
  const slug = c.decisions?.plan
  if (!slug) return null
  const session = (c.attempts ?? []).filter((a) => a.phase === 'plan').at(-1)?.id ?? null
  return session ? { session, hash: 'e1'.repeat(32) } : { session, slug, hash: 'e1'.repeat(32) }
}

export function linksOf(c, taskState = 'open') {
  if (!c || c.status) return c
  return {
    channel: c.channel,
    task: c.kind === 'item' ? { id: c.id, title: c.intent?.title ?? '', state: taskState } : null,
    plan: planOf(c),
    sessions: (c.attempts ?? []).map((a) => ({
      id: a.id,
      phase: a.phase,
      state: a.state,
      end_reason: a.end_reason ?? null,
      continued_from: a.continued_from ?? null,
      created_ms: a.created_ms ?? 0,
    })),
    reviews: (c.evidence?.reviews ?? []).map((r) => ({
      id: r.id,
      title: r.title,
      state: r.state,
      session_id: r.session_id ?? null,
      created_ms: r.created_ms ?? 0,
      url: /^https?:\/\//.test(r.publish_result ?? '') ? r.publish_result : null,
      forge_state: r.forge_state ?? null,
    })),
    branch: c.workspace?.branch ?? null,
  }
}
