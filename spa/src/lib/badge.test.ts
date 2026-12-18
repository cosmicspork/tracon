import { expect, test } from 'bun:test'
import { countedTitle, faviconLabel } from './badge'

test('the count goes in front of the title, and only once', () => {
  expect(countedTitle('tracon', 3)).toBe('(3) tracon')
  expect(countedTitle('(3) tracon', 4)).toBe('(4) tracon')
  expect(countedTitle(countedTitle('tracon', 2), 2)).toBe('(2) tracon')
})

test('nothing waiting leaves the bare title', () => {
  expect(countedTitle('(5) hoja · work', 0)).toBe('hoja · work')
  expect(countedTitle('tracon', 0)).toBe('tracon')
})

test('a title that only looks like a count is not cut', () => {
  expect(countedTitle('(draft) notes', 1)).toBe('(1) (draft) notes')
})

test('the favicon holds two glyphs at most', () => {
  expect(faviconLabel(1)).toBe('1')
  expect(faviconLabel(9)).toBe('9')
  expect(faviconLabel(10)).toBe('9+')
  expect(faviconLabel(240)).toBe('9+')
})
