import type { ChannelPlugin } from './types'

/** What the Plugins card says of one plugin on a channel (#1303): who owns
    its data, and which other nodes of the channel do not. */
export interface PluginDataRow {
  name: string
  /** The owner's name, or null with none named or none to name. */
  owner: string | null
  ownerText: string
  elsewhere: string
  /** Whether the operator can name an owner for it from here. */
  settable: boolean
}

export function pluginDataRow(
  plugin: ChannelPlugin,
  holders: string[],
  canSet: boolean,
  nodeName: (id: string) => string,
): PluginDataRow {
  const name = plugin.title ?? plugin.name
  if (!plugin.replica) {
    return { name, owner: null, ownerText: 'Each node', elsewhere: 'Every node keeps its own data.', settable: false }
  }
  if (!plugin.owner) {
    return {
      name,
      owner: null,
      ownerText: 'No owner yet',
      elsewhere: canSet
        ? 'Each node keeps its own data until you name an owner.'
        : 'Each node keeps its own data until an owner is named on a node that holds the operator key.',
      settable: canSet && holders.length > 0,
    }
  }
  const others = holders.filter((id) => id !== plugin.owner).map(nodeName)
  return {
    name,
    owner: nodeName(plugin.owner),
    ownerText: 'its data is kept here',
    elsewhere: others.length ? `Also on ${others.join(', ')}` : 'No other node holds the channel.',
    settable: false,
  }
}
