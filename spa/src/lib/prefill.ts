// A link that fills in a new session on Home (#1681, Labs `app-links`): an
// app of the operator's own links to `/#prompt=…&repository=…&title=…&origin=…`.
// The text is in the fragment, so it reaches no server and no server's log.
// It only fills the form: nothing here starts a session, and the form says
// where the text came from.

import { readIdentity } from './composerBar'

export interface Prefill {
  /** What the message box starts with. */
  prompt: string
  /** The repository, as `host/owner/name`; null for none, or one that is not a forge repository. */
  repository: string | null
  /** The page the work came from, kept on the session; null for none, or one that is not `https`. */
  origin: string | null
}

/** Longer than any prompt a person would read before starting it. */
const PROMPT_MAX = 32_000

/** An `https` address with no sign-in in it, or null: the rule the node keeps an origin by. */
export function httpsUrl(typed: string): string | null {
  try {
    const url = new URL(typed.trim())
    return url.protocol === 'https:' && !url.username && !url.password ? url.href : null
  } catch {
    return null
  }
}

/** The text as it reads: no control characters, and none that hide or reorder what is around them. */
function visible(text: string): string {
  return text
    .replace(/\r\n?/g, '\n')
    .replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u200b-\u200f\u202a-\u202e\u2060-\u2069\ufeff]|[\u{e0000}-\u{e007f}]/gu, '')
}

/** What the address's fragment asks to fill in, or null when it names nothing to fill in. */
export function parsePrefill(hash: string): Prefill | null {
  const params = new URLSearchParams(hash.replace(/^#/, ''))
  const text = visible(params.get('prompt') ?? '').trim()
  const title = visible(params.get('title') ?? '').replace(/\s+/g, ' ').trim()
  // The first line names the work (it is a new task's title), so a title the
  // prompt does not already open with goes there.
  const prompt = (!title || text.startsWith(title) ? text : `${title}\n\n${text}`).trim().slice(0, PROMPT_MAX)
  const repository = readIdentity(params.get('repository') ?? '')
  const named = typeof repository === 'string' ? repository : null
  if (!prompt && !named) return null
  return { prompt, repository: named, origin: httpsUrl(params.get('origin') ?? '') }
}
