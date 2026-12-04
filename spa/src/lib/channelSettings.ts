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
