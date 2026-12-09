import { expect, test } from 'bun:test'
import { ICON } from './icons'
import { memoryIcon } from './memories'

test('each memory kind has its glyph, and an unknown kind reads as a memory', () => {
  expect(memoryIcon('directive')).toBe(ICON.operator)
  expect(memoryIcon('fact')).toBe(ICON.read)
  expect(memoryIcon('lesson')).toBe(ICON.memory)
  expect(memoryIcon('episode')).toBe(ICON.duration)
  expect(memoryIcon('hunch')).toBe(ICON.memory)
})
