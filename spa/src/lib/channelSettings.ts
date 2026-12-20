import type { RepoEntry } from './types'
// Lines the Settings card shows for a channel setting waiting for the
// operator (`ChannelSettingsWaiting.svelte`).

/** One line for a manifest item or a grant as it would apply. */
export function settingLine(kind: string, value: unknown): string {
  if (!value || typeof value !== 'object') return 'nothing'
  const v = value as Record<string, unknown>
  if (kind === 'manifest') {
    const body = typeof v.body === 'string' ? v.body : ''
    const first = body.split('\n')[0] ?? ''
    return first.length > 80 ? `${first.slice(0, 80)}…` : first || '(empty)'
  }
  return `${v.verdict ?? 'allow'} ${v.action ?? ''} ${v.target ?? ''}`.trim()
}

/** What the key names: `manifest/<kind>/<name>` or `grant/<id>`. */
export function settingName(key: string): string {
  const [head, ...rest] = key.split('/')
  if (head === 'manifest') return `${rest[0] ?? ''} ${rest.slice(1).join('/')}`.trim()
  return `grant ${rest.join('/')}`
}

/** One line for a repository's setup, as a channel's record or a node's change holds it. */
export function repoSetupLine(entry: RepoEntry | null | undefined): string {
  if (!entry) return 'no setup'
  const parts: string[] = []
  if (entry.build?.length) parts.push(`${entry.build.length} build step${entry.build.length === 1 ? '' : 's'}`)
  else if (entry.dockerfile) parts.push(`builds ${entry.dockerfile}`)
  if (entry.prepare?.length) parts.push(`${entry.prepare.length} prepare`)
  parts.push(entry.checks?.length ? `checks: ${entry.checks.join(', ')}` : 'no checks')
  if (entry.egress?.length) parts.push(`egress ${entry.egress.join(', ')}`)
  return parts.join(' · ')
}
