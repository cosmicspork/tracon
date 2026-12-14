import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { Glob } from 'bun'
import { appCss } from './app-css'

test("the stylesheet tests render with has @tracon/ui's tokens and base inlined", () => {
  const css = appCss()
  expect(css).not.toContain('@import')
  expect(css).toContain('--wash-wait')
  expect(css).toContain('.btn.p')
  expect(css).toContain('textarea.grow')
})

// A class app.css styles at the top level applies to every element carrying
// it, so a component that styles the same name for its own element gets the
// global rule too (#1259: the queue's .meter clipped Settings' usage rows to
// a 64×4 bar). The leading class of each selector is the name a rule is for.
function leadingClasses(css: string): Set<string> {
  const out = new Set<string>()
  for (const m of css.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/([^{}]+)\{/g)) {
    const sel = m[1].trim()
    if (sel.startsWith('@')) continue
    for (const part of sel.split(',')) {
      const first = part.trim().replace(/^:global\(/, '').split(/[\s>+~]/)[0]
      const c = first.match(/\.([a-zA-Z][\w-]*)/)
      if (c) out.add(c[1])
    }
  }
  return out
}

// The rows, page parts and controls @tracon/ui's base.css shares with plugin
// pages (#1453) are global names too.
const SHARED = [
  'qrow', 'qrow-meta', 'slots', 'phead', 'toolbar', 'crumb', 'input', 'select', 'field', 'fgrid', 'pick', 'ck',
  'card', 'kv', 'dt', 'steps', 'codebox', 'secnav', 'lbl-caps', 'decision-page',
]

// Components that style a global class to extend that same element (a
// variant of the queue row, a decision page's facts), not a different one.
const EXTENDS: Record<string, string[]> = {
  'src/components/ExternalAgents.svelte': ['qrow'],
  'src/components/RemoteAgents.svelte': ['qrow'],
  'src/routes/IssueDraft.svelte': ['kv'],
}

test("no component styles one of app.css's or base.css's shared classes for a different element", () => {
  const spa = new URL('../../', import.meta.url).pathname
  const base = leadingClasses(readFileSync(new URL('../../../packages/ui/base.css', import.meta.url), 'utf8'))
  expect([...base]).toEqual(expect.arrayContaining(SHARED))
  const global = new Set([...leadingClasses(readFileSync(new URL('../app.css', import.meta.url), 'utf8')), ...SHARED])
  const clashes: string[] = []
  for (const file of new Glob('src/**/*.svelte').scanSync(spa)) {
    const source = readFileSync(spa + file, 'utf8')
    const styles = [...source.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((m) => m[1]).join('\n')
    for (const name of leadingClasses(styles)) {
      if (global.has(name) && !(EXTENDS[file] ?? []).includes(name)) clashes.push(`${file}: .${name}`)
    }
  }
  expect(clashes).toEqual([])
})

test('the queue meter and meta line do not share names with ChannelMeters or the transcript', () => {
  const global = leadingClasses(readFileSync(new URL('../app.css', import.meta.url), 'utf8'))
  expect(global.has('meter')).toBe(false)
  expect(global.has('qmeta')).toBe(false)
  expect(global.has('qmeter')).toBe(false)
})

// The pieces #1261 moved into @tracon/ui's base.css are global names too: no
// component may style one of them for an element of its own.
test("no component styles @tracon/ui's meter, popover or spinner for an element of its own", () => {
  const spa = new URL('../../', import.meta.url).pathname
  const base = leadingClasses(readFileSync(new URL('../../../packages/ui/base.css', import.meta.url), 'utf8'))
  const shared = ['meter-bar', 'popover', 'spin']
  expect([...base]).toEqual(expect.arrayContaining(shared))
  const clashes: string[] = []
  for (const file of new Glob('src/**/*.svelte').scanSync(spa)) {
    const source = readFileSync(spa + file, 'utf8')
    const styles = [...source.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((m) => m[1]).join('\n')
    for (const name of leadingClasses(styles)) if (shared.includes(name)) clashes.push(`${file}: .${name}`)
  }
  expect(clashes).toEqual([])
})
