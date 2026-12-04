// Which channels Settings' channel switcher offers, and which it shows
// (`settingsChannel`). Pure, so it tests flat.

import type { ChannelInfo } from './types'

/** The open channels a picker offers: not archived, not the mesh's own. */
export function pickableChannels(channels: ChannelInfo[]): ChannelInfo[] {
  return channels.filter((c) => !c.archived && !c.name.startsWith('@'))
}

/** The channel the tab shows: the one picked while it is open, else the first open one. */
export function shownChannel(channels: ChannelInfo[], picked: string): string {
  const open = pickableChannels(channels)
  return open.find((c) => c.name === picked)?.name ?? open[0]?.name ?? ''
}
