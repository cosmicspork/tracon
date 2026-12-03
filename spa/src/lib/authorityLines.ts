// What a session may and may not do, in short lines: the summary the kind
// chip's popover shows and the authority panel opens with. Both read the
// node's own answer (`GET /api/sessions/{id}/authority`) through this one
// function, so the two cannot disagree with each other; neither decides
// anything the node's policy did not already decide.
import { formatTokens } from './format'
import type { ActionStanding, SessionAuthority } from './types'

export interface AuthorityLine {
  /** True: something it may do (a tick). False: something it may not (a cross). */
  may: boolean
  text: string
}

/** The node's gated actions, as an operator would say them. */
const ACTION_WORDS: Record<string, string> = {
  merge: 'merge',
  publish: 'publish',
  deploy: 'deploy',
  plugin_call: "call plugins' tools",
  fetch: 'fetch from the web',
}

/** The most names a line lists before it counts the rest. */
const LISTED = 4

function list(names: string[]): string {
  if (names.length <= LISTED) return joined(names)
  return `${names.slice(0, LISTED).join(', ')} and ${names.length - LISTED} more`
}

function joined(names: string[]): string {
  if (names.length < 2) return names.join('')
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`
}

function capitalised(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1)
}

/** A plugin's or another MCP server's tool is namespaced `<name>__<tool>`. */
function namespace(tool: string): string | null {
  const at = tool.indexOf('__')
  return at > 0 ? tool.slice(0, at) : null
}

/** Where the repository it works on is, said briefly: a managed clone's
 * forge identity rather than the node's path to it. */
export function repoLabel(repo: string): string {
  const parts = repo.split('/').filter(Boolean)
  const at = parts.lastIndexOf('repos')
  if (at >= 0 && parts.length - at > 3) return parts.slice(at + 2).join('/')
  return parts.length > 2 ? parts.slice(-2).join('/') : repo
}

export function authorityLines(view: SessionAuthority, phase?: string): AuthorityLine[] {
  const lines: AuthorityLine[] = []
  const { access } = view
  const repo = access.repo ? repoLabel(access.repo) : null
  if (repo) {
    lines.push({
      may: true,
      text:
        phase === 'review'
          ? `Read ${repo} at ${access.branch || 'its revision'}`
          : `Read and change ${repo}${access.branch ? ` on ${access.branch}` : ''}`,
    })
  }

  const reads = access.also_read ?? []
  if (reads.length) {
    lines.push({
      may: true,
      text: `Read ${list(reads.map((r) => repoLabel(r.repository)))} beside it, without changing ${reads.length === 1 ? 'it' : 'them'}`,
    })
  }

  if (phase === 'coordinator') {
    lines.push({ may: true, text: 'Start, read, message and stop sessions on its channel' })
    lines.push({ may: true, text: 'Run commands in an empty scratch folder in its sandbox' })
  } else if (access.workspace_in === 'host') {
    lines.push({ may: true, text: `Work in ${access.workspace} on the harness's own host` })
  } else {
    const hosts = access.egress
    lines.push({
      may: true,
      text: hosts.length
        ? `Run commands in its sandbox; reach ${list(hosts)}`
        : 'Run commands in its sandbox',
    })
  }

  if (access.credentials.length) {
    lines.push({ may: true, text: `Use the ${list(access.credentials)} credential${access.credentials.length === 1 ? '' : 's'}` })
  }

  const tools = view.actions.filter((a) => a.surface === 'tool')
  const gated = view.actions.filter((a) => a.surface !== 'tool')
  const words = (actions: ActionStanding[]) => actions.map((a) => ACTION_WORDS[a.name] ?? a.name)
  const allowed = gated.filter((a) => a.verdict === 'allow')
  const asked = gated.filter((a) => a.verdict === 'ask')
  const denied = gated.filter((a) => a.verdict === 'deny')
  if (allowed.length) lines.push({ may: true, text: `${capitalised(joined(words(allowed)))} without asking` })
  if (asked.length) lines.push({ may: true, text: `Ask you to ${joined(words(asked))}` })

  const plugins = [...new Set(tools.filter((t) => t.verdict !== 'deny').map((t) => namespace(t.name)).filter((n): n is string => !!n))]
  if (plugins.length) {
    lines.push({ may: true, text: `Use the tools of ${list(plugins)}` })
  }

  const limit = view.limits.budget_tokens
  if (limit > 0) lines.push({ may: true, text: `Spend up to ${formatTokens(limit)} tokens` })

  if (denied.length) lines.push({ may: false, text: capitalised(joined(words(denied))) })
  const refusedTools = tools.filter((t) => t.verdict === 'deny').map((t) => t.name)
  if (refusedTools.length) lines.push({ may: false, text: `Use ${list(refusedTools)}` })
  if (phase === 'coordinator') {
    lines.push({ may: false, text: 'Read a repository, submit a change for review, or answer a card' })
  }
  if (access.workspace_in !== 'host') {
    lines.push({
      may: false,
      text: access.egress.length ? 'Reach any other host without asking' : 'Reach any host without asking',
    })
  }
  if (!view.policy.trusted) {
    lines.push({ may: false, text: 'Do anything unasked: no valid signed policy, so every request is asked' })
  }
  return lines
}
