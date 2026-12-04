import { describe, expect, test } from 'bun:test'
import { pluginDataRow } from './pluginOwners'
import type { ChannelPlugin } from './types'

const plugin = (over: Partial<ChannelPlugin>): ChannelPlugin => ({
  name: 'hours',
  title: null,
  installed: true,
  replica: true,
  owner: null,
  owner_since_ms: null,
  ...over,
})
const names: Record<string, string> = { a: 'home', b: 'laptop', c: 'work-mac' }
const nodeName = (id: string) => names[id] ?? id

describe('pluginDataRow', () => {
  test('a plugin that does not opt in stays on each node', () => {
    const row = pluginDataRow(plugin({ replica: false }), ['a', 'b'], true, nodeName)
    expect(row.ownerText).toBe('Each node')
    expect(row.settable).toBe(false)
  })

  test('an opted-in plugin with no owner is settable only where the key is', () => {
    expect(pluginDataRow(plugin({}), ['a', 'b'], true, nodeName).settable).toBe(true)
    const elsewhere = pluginDataRow(plugin({}), ['a', 'b'], false, nodeName)
    expect(elsewhere.settable).toBe(false)
    expect(elsewhere.elsewhere).toContain('operator key')
  })

  test('an owned plugin names its owner and the other holders', () => {
    const row = pluginDataRow(plugin({ owner: 'a', title: 'Hours' }), ['a', 'b', 'c'], true, nodeName)
    expect(row.name).toBe('Hours')
    expect(row.owner).toBe('home')
    expect(row.elsewhere).toBe('Also on laptop, work-mac')
    expect(row.settable).toBe(false)
  })
})
