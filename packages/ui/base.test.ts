import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'

const css = readFileSync(new URL('./base.css', import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')

test('base.css defines the row tones and the gutter once', () => {
  expect(css.match(/\.tone-wait \{/g)?.length).toBe(1)
  expect(css.match(/\.gutter \{/g)?.length).toBe(1)
})

// The parts the interface's screens share with plugin pages (#1453). Each
// is part of the package's contract: renaming or removing one breaks a page.
test('base.css carries every shared row, page and control part', () => {
  const parts = [
    '.qrow', '.qrow-meta', 'a.qrow:hover', '.slots', '.phead', '.toolbar', '.crumb', 'a.btn',
    '.input', '.select', '.field', '.fgrid', '.pick', '.ck', '.card', '.chead', 'details.card',
    '.sub', '.kv', '.kv.two', '.dt', '.steps', '.step', '.codebox', '.on-s1 .segmented.compact',
    '.secnav', '.lbl-caps', '.decision-page', '.dochead', '.decide', '.ph', '.ph-box', '.ph-row', '.ph-what',
  ]
  const missing = parts.filter((p) => !css.includes(p))
  expect(missing).toEqual([])
})

test("an input and a select set background-color, not background, so the select's chevron survives", () => {
  const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].filter((m) => /\.(input|select)\b/.test(m[1]) && !/\.pick\b/.test(m[1]))
  expect(rules.length).toBeGreaterThan(0)
  for (const [, , body] of rules) expect(body).not.toMatch(/(^|;|\s)background:/)
})
