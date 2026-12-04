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
    expect(row.elsewhere).toBe('Read copies on laptop, work-mac')
    expect(row.settable).toBe(true)
    expect(row.action).toBe('Move data')
    expect(row.choices).toEqual(['b', 'c'])
    expect(pluginDataRow(plugin({ owner: 'a' }), ['a', 'b'], false, nodeName).settable).toBe(false)
    expect(pluginDataRow(plugin({ owner: 'a' }), ['a'], true, nodeName).settable).toBe(false)
  })

  test('a move under way says where to and is not offered again', () => {
    const now = 1_000_000
    const moving = { from: 'a', to: 'b', started_ms: now - 40_000 }
    const row = pluginDataRow(plugin({ owner: 'a', moving }), ['a', 'b'], true, nodeName, 'a', now)
    expect(row.ownerText).toBe('its data is moving to laptop, started 40s ago')
    expect(row.settable).toBe(false)
    const done = pluginDataRow(plugin({ owner: 'b', moving }), ['a', 'b'], true, nodeName, 'a', now)
    expect(done.ownerText).toBe('its data is kept here')
  })

  test('the owner says when it last sent a snapshot', () => {
    const now = 1_000_000
    const sent = { sha256: 'x', taken_ms: now - 20_000, pieces: 1 }
    const row = pluginDataRow(plugin({ owner: 'a', sent }), ['a', 'b'], true, nodeName, 'a', now)
    expect(row.elsewhere).toBe('laptop: read copies · snapshot sent 20s ago')
    const none = pluginDataRow(plugin({ owner: 'a' }), ['a', 'b'], true, nodeName, 'a', now)
    expect(none.elsewhere).toBe('laptop: read copies · no snapshot sent yet')
  })

  test('another node says how old its read copy is', () => {
    const now = 1_000_000
    const copy = { sha256: 'x', version: '0.1.0', schema: 1, taken_ms: now - 120_000, received_ms: now, from: 'a' }
    const row = pluginDataRow(plugin({ owner: 'a', copy }), ['a', 'b', 'c'], false, nodeName, 'b', now)
    expect(row.elsewhere).toBe('laptop: read copy, 2m old · also work-mac')
    const none = pluginDataRow(plugin({ owner: 'a' }), ['a', 'b'], false, nodeName, 'b', now)
    expect(none.elsewhere).toBe('laptop: no read copy yet')
    const newer = { ...copy, schema: 3, version: '0.5.0' }
    const waiting = pluginDataRow(plugin({ owner: 'a', copy, newer }), ['a', 'b'], false, nodeName, 'b', now)
    expect(waiting.elsewhere).toBe(
      "laptop: read copy, 2m old; its build can't read the newest copy (schema 3, from 0.5.0) until the plugin is updated",
    )
  })
})
