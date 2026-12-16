// What a review publishes after (`submit_review`'s `after`), in the words the
// review page and the home row use. The node reads where each dependency
// stands; this only words it and says what an approval must carry.

import { nameOf } from './names'
import type { ReviewDependencies, ReviewDependency } from './types'

/** The dependencies an approval still waits on. */
export function unmet(deps: ReviewDependencies | null | undefined): ReviewDependency[] {
  return (deps?.after ?? []).filter((d) => !d.satisfied)
}

/** `waits on <name> · <state>` for each one not satisfied, or null when none is. */
export function waitsOnLine(deps: ReviewDependencies | null | undefined): string | null {
  const waiting = unmet(deps)
  if (waiting.length === 0) return null
  return waiting.map((d) => `waits on ${nameOf('review', d.review_id)} · ${d.says}`).join(', ')
}

/** Waiting on a merge is what the forge, asked as the page opens, can settle. */
const ASKED = 'waiting on merge'

/**
 * While the forge is being asked: `waits for GitHub to say whether <name>
 * has merged` for each dependency it can settle, else the line as it stands.
 */
export function checkingLine(deps: ReviewDependencies | null | undefined, provider: string): string | null {
  const asked = unmet(deps).filter((d) => d.says === ASKED)
  if (asked.length === 0) return waitsOnLine(deps)
  const names = asked.map((d) => nameOf('review', d.review_id)).join(', ')
  return `waits for ${forgeName(provider)} to say whether ${names} ${asked.length > 1 ? 'have' : 'has'} merged`
}

/** Whether a dependency is one the forge is being asked about. */
export function asked(d: ReviewDependency): boolean {
  return !d.satisfied && d.says === ASKED
}

function forgeName(provider: string): string {
  return provider === 'gitlab' ? 'GitLab' : provider === 'github' ? 'GitHub' : 'the forge'
}

/**
 * The reason an approval made anyway carries, kept as the verdict's reason
 * on the node; undefined when nothing waits, so an ordinary approval sends
 * none.
 */
export function anywayReason(deps: ReviewDependencies | null | undefined): string | undefined {
  const line = waitsOnLine(deps)
  return line ? `Approved anyway: ${line}` : undefined
}

/** The home row's `after <name>, <name>`, or null for a review that names none. */
export function afterLine(after: string[] | undefined): string | null {
  if (!after?.length) return null
  return `after ${after.map((id) => nameOf('review', id)).join(', ')}`
}
