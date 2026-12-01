// Every icon the interface draws must be in the font subset, or it draws as a
// blank box: the codepoints in icons.ts and in subset-fonts.sh agree.
import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { ICON } from './icons'

test('every icon is kept by the font subset', () => {
  const script = readFileSync(new URL('../../../packages/ui/scripts/subset-fonts.sh', import.meta.url), 'utf8')
  const kept = new Set(
    [...script.matchAll(/icons\+?="([^"]+)"/g)].flatMap((m) => m[1].split(',').map((s) => s.trim().replace(/^,/, ''))).filter(Boolean),
  )
  const missing = Object.entries(ICON)
    .map(([name, ch]) => [name, ch.codePointAt(0)!.toString(16).toUpperCase()] as const)
    .filter(([, hex]) => !kept.has(hex))
  expect(missing).toEqual([])
})
