// Which channel a plugin's page opens on. A plugin runs per channel, and only
// on the channels it is offered on (`offered_on`), so the choice is among
// those: the address's `?channel=`, else the node's default channel when the
// plugin is offered there, else the first it is offered on. A channel in the
// address that the plugin is not offered on is an error, never a silent
// fall back to another.

import type { PluginSummary } from './types'

/** The channel a plugin opens on with none named, or null when it is offered on none. */
export function pluginDefaultChannel(offered: string[] | null | undefined, nodeDefault?: string | null): string | null {
  const on = offered ?? []
  if (nodeDefault && on.includes(nodeDefault)) return nodeDefault
  return on[0] ?? null
}

/** The channels besides the default one, each a button beside the plugin's row. */
export function otherChannels(offered: string[] | null | undefined, nodeDefault?: string | null): string[] {
  const first = pluginDefaultChannel(offered, nodeDefault)
  return (offered ?? []).filter((c) => c !== first)
}

/** A plugin page's address, on `channel` when one is named. */
export function pluginHref(name: string, channel?: string | null): string {
  const base = `/plugins/${encodeURIComponent(name)}`
  return channel ? `${base}?channel=${encodeURIComponent(channel)}` : base
}

export type PageChannel = { channel: string } | { error: string }

/** The channel the page at `search` (`?channel=`) opens `plugin` on, or why it cannot open. */
export function pageChannel(search: string, plugin: PluginSummary | undefined, nodeDefault?: string | null): PageChannel {
  if (!plugin || plugin.state === 'removed') return { error: 'not installed on this node' }
  if (!plugin.active?.ui) return { error: 'has no page' }
  const offered = plugin.offered_on ?? []
  const named = new URLSearchParams(search).get('channel')
  if (named) {
    if (offered.includes(named)) return { channel: named }
    return { error: `is not offered on channel ${named}` }
  }
  const first = pluginDefaultChannel(offered, nodeDefault)
  return first ? { channel: first } : { error: 'is not offered on any channel' }
}

/** The browser tab's title while a plugin's page is open. */
export function pluginTabTitle(title: string, channel: string): string {
  return `${title} · ${channel}`
}

/** The sandbox a plugin page is framed in: scripts, forms, downloads and
    dialogs, but no popups and no top-level navigation, so the frame cannot
    take the interface with it. Never allow-same-origin: the page is served on
    this interface's own origin, and that would hand it the interface's cookie
    and storage. The node's answer carries the same sandbox in its CSP, so the
    page's origin is opaque even framed by something else. */
export const PLUGIN_FRAME_SANDBOX = 'allow-scripts allow-forms allow-downloads allow-modals'

/** What the frame delegates beyond its sandbox: writing the clipboard (on a
    user gesture), never reading it. Chromium refuses the Clipboard API in a
    cross-origin frame unless the frame's `allow` names it, and an opaque
    origin is named only by `*`. */
export const PLUGIN_FRAME_ALLOW = 'clipboard-write *'

/** `url` as the node answered it, a path on its origin, made whole against
    this page's address, so the bridges and the frame read it alike. */
export function frameUrl(url: string, base: string): string {
  try {
    return new URL(url, base).toString()
  } catch {
    return url
  }
}
