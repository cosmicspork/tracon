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

// Components that style a global class to extend that same element (a
// variant of the queue row), not a different one.
const EXTENDS: Record<string, string[]> = {
  'src/components/ExternalAgents.svelte': ['qrow'],
}

test("no component styles one of app.css's global classes for a different element", () => {
  const spa = new URL('../../', import.meta.url).pathname
  const global = leadingClasses(readFileSync(new URL('../app.css', import.meta.url), 'utf8'))
  expect([...global]).toEqual(expect.arrayContaining(['qrow', 'qrow-meta', 'qmeter']))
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
})
