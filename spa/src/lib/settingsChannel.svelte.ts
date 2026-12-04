// Which channel Settings' Channels tab shows (#1300): one channel at a time,
// as the Nodes tab shows one node, so a page never mixes one channel's
// repositories with another's models. Empty until picked: the first open
// channel then (`shownChannel`).

class SettingsChannel {
  /** The channel picked, or empty for the first open one. */
  channel = $state('')

  pick(next: string) {
    this.channel = next
  }
}

export const settingsChannel = new SettingsChannel()

export { pickableChannels, shownChannel } from './channelPick'
