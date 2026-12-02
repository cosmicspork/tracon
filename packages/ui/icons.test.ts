// Every icon the interface draws must be in the font subset, or it draws as a
// blank box. subset-fonts.sh reads the codepoints from icons.ts, so this
// checks that its reading of the file finds every icon, and nothing else.
import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { CALL_ICON, ICON } from './icons'

const script = readFileSync(new URL('./scripts/subset-fonts.sh', import.meta.url), 'utf8')
const source = readFileSync(new URL('./icons.ts', import.meta.url), 'utf8')

test('the subset script reads its icons from icons.ts', () => {
  expect(script).toContain('icons.ts')
  expect(script).toContain("grep -oE 'cp\\(0x[0-9A-Fa-f]+\\)'")
})

test("the script's reading of icons.ts finds exactly the icons it names", () => {
  // The same pattern subset-fonts.sh greps for.
  const read = new Set([...source.matchAll(/cp\(0x([0-9A-Fa-f]+)\)/g)].map((m) => m[1].toUpperCase()))
  const named = new Set(Object.values(ICON).map((ch) => ch.codePointAt(0)!.toString(16).toUpperCase()))
  expect([...named].sort()).toEqual([...read].sort())
})

test('each icon is one character, and every call kind has one', () => {
  for (const ch of Object.values(ICON)) expect([...ch]).toHaveLength(1)
  for (const ch of Object.values(CALL_ICON)) expect(Object.values(ICON)).toContain(ch)
})
