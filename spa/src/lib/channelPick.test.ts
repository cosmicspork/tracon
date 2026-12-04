import { expect, test } from 'bun:test'
import { pickableChannels, shownChannel } from './channelPick'
import type { ChannelInfo } from './types'

const ch = (name: string, archived = false) => ({ name, archived }) as unknown as ChannelInfo

test("the Channels tab shows the picked channel while it is open, else the first open one", () => {
  const channels = [ch('@mesh'), ch('old', true), ch('personal'), ch('work')]
  expect(pickableChannels(channels).map((c) => c.name)).toEqual(['personal', 'work'])
  expect(shownChannel(channels, '')).toBe('personal')
  expect(shownChannel(channels, 'work')).toBe('work')
  // Archived since it was picked, or never one: the first open one.
  expect(shownChannel(channels, 'old')).toBe('personal')
  expect(shownChannel(channels, '@mesh')).toBe('personal')
  expect(shownChannel([ch('old', true)], 'old')).toBe('')
})
