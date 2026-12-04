import { formatAge } from './format'
import type { ChannelPlugin } from './types'

/** What the Plugins card says of one plugin on a channel (#1303): who owns
    its data, and which other nodes of the channel do not. */
export interface PluginDataRow {
  name: string
  /** The owner's name, or null with none named or none to name. */
  owner: string | null
  ownerText: string
  elsewhere: string
  /** Whether the operator can name an owner for it from here, or move
      its data to another node. */
  settable: boolean
  /** What the button does: name the first owner, or move the data. */
  action: 'Set owner' | 'Move data'
  /** The nodes the operator can pick. */
  choices: string[]
}

export function pluginDataRow(
  plugin: ChannelPlugin,
  holders: string[],
  canSet: boolean,
  nodeName: (id: string) => string,
  selfId = '',
  now = Date.now(),
): PluginDataRow {
  const name = plugin.title ?? plugin.name
  if (!plugin.replica) {
    return {
      name,
      owner: null,
      ownerText: 'Each node',
      elsewhere: 'Every node keeps its own data.',
      settable: false,
      action: 'Set owner',
      choices: [],
    }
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
      action: 'Set owner',
      choices: holders,
    }
  }
  const others = holders.filter((id) => id !== plugin.owner)
  let elsewhere: string
  if (!others.length) {
    elsewhere = 'No other node holds the channel.'
  } else if (selfId && selfId === plugin.owner) {
    const sent = plugin.sent ? `snapshot sent ${formatAge(plugin.sent.taken_ms, now)} ago` : 'no snapshot sent yet'
    elsewhere = `${others.map(nodeName).join(', ')}: read copies · ${sent}`
  } else if (selfId && others.includes(selfId)) {
    const copy = plugin.copy ? `read copy, ${formatAge(plugin.copy.taken_ms, now)} old` : 'no read copy yet'
    const newer = plugin.newer ? `; its build can't read the newest copy (schema ${plugin.newer.schema}, from ${plugin.newer.version}) until the plugin is updated` : ''
    const rest = others.filter((id) => id !== selfId).map(nodeName)
    elsewhere = `${nodeName(selfId)}: ${copy}${newer}${rest.length ? ` · also ${rest.join(', ')}` : ''}`
  } else {
    elsewhere = `Read copies on ${others.map(nodeName).join(', ')}`
  }
  const moving = plugin.moving && plugin.moving.from === plugin.owner ? plugin.moving : null
  return {
    name,
    owner: nodeName(plugin.owner),
    ownerText: moving
      ? `its data is moving to ${nodeName(moving.to)}, started ${formatAge(moving.started_ms, now)} ago`
      : 'its data is kept here',
    elsewhere,
    settable: canSet && others.length > 0 && !moving,
    action: 'Move data',
    choices: others,
  }
}
