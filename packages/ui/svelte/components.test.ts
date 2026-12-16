import { describe, expect, test } from 'bun:test'
import { createRawSnippet } from 'svelte'
import { render } from 'svelte/server'
import { segmentedKey } from '../segmented'
import { Banner, Bloom, Card, CARD_SCOPE, Empty, Help, LoadGate, Placeholder, Row, SectionHeader, SectionNav, Segmented, SideButton, Toggle, WordDiff } from './index.js'

const html = (component: unknown, props: Record<string, unknown> = {}) =>
  render(component as never, { props } as never)
    .body.replace(/<!--[^>]*-->/g, '')
    // Scoping classes are the compiler's, not the component's markup.
    .replace(/ class="svelte-[a-z0-9]+"/g, '')
    .replace(/ svelte-[a-z0-9]+/g, '')
    .trim()
const text = (s: string) => createRawSnippet(() => ({ render: () => `<span>${s}</span>` }))

describe('Row', () => {
  test('a link, a button, or plain and dimmed when off', () => {
    expect(html(Row, { href: '/x', children: text('t') })).toContain('<a class="tr-row')
    expect(html(Row, { onclick: () => {}, expanded: true, children: text('t') })).toMatch(/<button[^>]*aria-expanded="true"/)
    const off = html(Row, { href: '/x', off: true, children: text('t') })
    expect(off).not.toContain('<a')
    expect(off).toMatch(/class="tr-row[^"]* off/)
    expect(off).toContain('aria-disabled="true"')
  })

  test('renders its lead, content and side buttons in order, and only the row without them', () => {
    const full = html(Row, { href: '/x', lead: text('lead'), children: text('body'), actions: text('side') })
    expect(full.indexOf('lead')).toBeLessThan(full.indexOf('body'))
    expect(full.indexOf('body')).toBeLessThan(full.indexOf('side'))
    // Full width without actions: the line holds the row and nothing else.
    const bare = html(Row, { href: '/x', children: text('body') })
    expect(bare).toMatch(/^<div class="tr-line"><a [^>]*><span>body<\/span><\/a>\s*<\/div>$/)
  })

  test('a tone puts its bar-and-wash class on the row, and no tone renders as before', () => {
    expect(html(Row, { href: '/x', tone: 'wait', children: text('t') })).toMatch(/<a class="tr-row tone-wait[ "]/)
    expect(html(Row, { onclick: () => {}, tone: 'run', children: text('t') })).toMatch(/<button class="tr-row tone-run[ "]/)
    expect(html(Row, { tone: 'none', children: text('t') })).toMatch(/<div class="tr-row tone-none[ "]/)
    expect(html(Row, { href: '/x', off: true, tone: 'crit' })).toMatch(/class="tr-row tone-crit[^"]* off/)
    expect(html(Row, { href: '/x', children: text('t') })).not.toContain('tone-')
  })

  test('takes a gap and a height floor', () => {
    expect(html(Row, { href: '/x', gap: 14, minHeight: 52 })).toContain('style="gap: 0 14px; min-height: 52px;"')
  })
})

test('SideButton is a link with href, else a button', () => {
  expect(html(SideButton, { href: '/y', label: 'Open on work', children: text('work') })).toMatch(/<a class="tr-side[^"]*" href="\/y" aria-label="Open on work"/)
  expect(html(SideButton, { onclick: () => {}, children: text('dismiss') })).toMatch(/<button class="tr-side[^"]*" type="button"/)
})

test('Banner takes a tone, a bold detail and an action', () => {
  const out = html(Banner, { tone: 'crit', detail: 'database is locked', role: 'alert', children: text('Could not load'), action: text('Retry') })
  expect(out).toMatch(/class="banner crit[^"]*" role="alert"/)
  expect(out).toContain('<b>· database is locked</b>')
  expect(out.indexOf('database')).toBeLessThan(out.indexOf('Retry'))
  expect(html(Banner, { children: text('plain') })).toMatch(/class="banner [^"]*"/)
})

test('Empty says it is loading as a status', () => {
  expect(html(Empty, { children: text('None yet.') })).toBe('<div class="empty"><span>None yet.</span></div>')
  expect(html(Empty, { loading: true, children: text('Loading…') })).toContain('role="status"')
  expect(html(Empty, { children: text('None.'), action: text('Start one') })).toContain('Start one')
})

test('SectionHeader puts its detail in bold and its aside to the right', () => {
  const out = html(SectionHeader, { detail: 3, children: text('Running'), aside: text('all sessions') })
  expect(out).toContain('<b>3</b>')
  expect(out).toMatch(/<span class="tr-aside[^"]*"><span>all sessions<\/span><\/span>/)
  expect(html(SectionHeader, { children: text('Running') })).not.toContain('<b>')
})

test('Banner with an icon is a status line: icon, text, action, then more', () => {
  const out = html(Banner, {
    tone: 'info',
    icon: '!',
    children: text('<strong>Restart</strong> to finish'),
    action: text('Restart now'),
    more: text('details'),
    'data-line': 'restart',
  })
  expect(out).toMatch(/class="banner info[^"]*"/)
  expect(out).toContain('data-line="restart"')
  expect(out).toContain('<span class="gi" aria-hidden="true">!</span>')
  const at = (s: string) => out.indexOf(s)
  expect(at('class="gi"')).toBeLessThan(at('class="txt"'))
  expect(at('class="txt"')).toBeLessThan(at('class="act"'))
  expect(at('class="act"')).toBeLessThan(at('class="more"'))
  // Without an icon the markup is as it was: no columns.
  expect(html(Banner, { tone: 'info', children: text('news') })).not.toContain('class="gi"')
  // A page's own class joins the banner's.
  expect(html(Banner, { tone: 'crit', class: 'cerr', children: text('x') })).toMatch(/class="banner crit cerr[ "]/)
})

test('SectionHeader as a pill: the heading, its count, a rule, a hint and the aside', () => {
  const out = html(SectionHeader, { variant: 'pill', detail: 0, hint: 'until you open it', children: text('running'), aside: text('all') })
  expect(out).toMatch(/^<div class="tr-sec[^"]*"><h2 class="tr-pill">/)
  expect(out).toContain('<span class="tr-n">0</span>')
  expect(out).toContain('<span class="tr-rule" aria-hidden="true">')
  expect(out).toContain('<span class="tr-hint">until you open it</span>')
  expect(out.indexOf('tr-hint')).toBeLessThan(out.indexOf('tr-acts'))
  const turn = html(SectionHeader, { variant: 'pill', tag: 'span', rule: 'solid', id: 't-1', class: 'turn', children: text('turn 1') })
  expect(turn).toMatch(/^<div class="tr-sec turn[^"]*" id="t-1"><span class="tr-pill">/)
  expect(turn).toContain('class="tr-rule solid"')
  expect(turn).not.toContain('tr-n')
  expect(turn).not.toContain('tr-hint')
})

describe('Segmented', () => {
  const options = [
    { value: 'auto', label: 'Match system' },
    { value: 'light', label: 'Light' },
    { value: 'dark', label: 'Dark' },
  ]

  test('is a radiogroup with the chosen one checked and alone in the tab order', () => {
    const out = html(Segmented, { options, value: 'light', label: 'Colour scheme', onchange: () => {} })
    expect(out).toContain('role="radiogroup" aria-label="Colour scheme"')
    expect(out.match(/role="radio"/g)?.length).toBe(3)
    expect(out).toMatch(/aria-checked="true" tabindex="0" class="on">Light/)
    expect(out.match(/tabindex="0"/g)?.length).toBe(1)
  })

  test('compact is the small mono one', () => {
    expect(html(Segmented, { options, value: 'dark', label: 'Density', onchange: () => {}, compact: true })).toMatch(/^<div class="segmented compact"/)
    expect(html(Segmented, { options, value: 'dark', label: 'Density', onchange: () => {} })).toMatch(/^<div class="segmented"/)
  })

  test('arrow keys move the choice and wrap; Home and End go to the ends', () => {
    expect(segmentedKey('ArrowRight', 0, 3)).toBe(1)
    expect(segmentedKey('ArrowDown', 2, 3)).toBe(0)
    expect(segmentedKey('ArrowLeft', 0, 3)).toBe(2)
    expect(segmentedKey('ArrowUp', 1, 3)).toBe(0)
    expect(segmentedKey('Home', 2, 3)).toBe(0)
    expect(segmentedKey('End', 0, 3)).toBe(2)
    expect(segmentedKey('Enter', 0, 3)).toBeNull()
    expect(segmentedKey('ArrowRight', -1, 3)).toBe(1)
    expect(segmentedKey('ArrowRight', 0, 0)).toBeNull()
  })
})

test('Toggle is a labelled checkbox with a title and a hint', () => {
  const out = html(Toggle, { checked: true, title: 'Open the window at launch', hint: 'Off: menu bar only.', onchange: () => {} })
  expect(out).toMatch(/^<label class="toggle"><input type="checkbox" checked(="")?\/?>/)
  expect(out).toContain('<b>Open the window at launch</b><small>Off: menu bar only.</small>')
  expect(html(Toggle, { checked: false, title: 'Quit', onchange: () => {} })).not.toContain('<small>')
})

describe('Placeholder', () => {
  test("a list's rows, or a detail page's head, chips and card, with what is loading said once", () => {
    const list = html(Placeholder, { what: 'sessions' })
    expect(list.match(/class="ph-row"/g)?.length).toBe(3)
    expect(list).not.toContain('ph-chip')
    expect(list).toMatch(/<p class="ph-what" role="status">.*Loading sessions<\/p>/)
    expect(html(Placeholder, { what: 'sessions', rows: 5 }).match(/class="ph-row"/g)?.length).toBe(5)
    const detail = html(Placeholder, { shape: 'detail', what: 'the review' })
    expect(detail.match(/class="ph-row"/g)?.length).toBe(1)
    expect(detail.match(/ph-box ph-chip/g)?.length).toBe(3)
    expect(detail).toContain('class="ph-card"')
    expect(detail).toContain('Loading the review')
  })
  test('is busy and marked as a placeholder, with the shapes hidden from screen readers', () => {
    const out = html(Placeholder, { what: 'work' })
    expect(out).toMatch(/^<div class="ph" data-placeholder(="")? aria-busy="true">/)
    expect(out.match(/<div class="ph-row" aria-hidden="true">/g)?.length).toBe(3)
  })
})

describe('LoadGate', () => {
  test('says it is loading, then shows the answer', () => {
    const loading = html(LoadGate, { status: { loaded: false, error: null }, what: 'work', children: text('rows') })
    expect(loading).toContain('Loading work</p>')
    expect(loading).toContain('data-placeholder')
    expect(loading).not.toContain('rows')
    expect(html(LoadGate, { status: { loaded: true, error: null }, what: 'work', children: text('rows') })).toContain('rows')
  })
  test('a failure says why; one after an answer keeps it under the error', () => {
    const failed = html(LoadGate, { status: { loaded: false, error: 'locked' }, what: 'work', onretry: () => {}, children: text('rows') })
    expect(failed).toContain('Could not load work <b>· locked</b>')
    expect(failed).toContain('Retry')
    expect(failed).not.toContain('rows')
    const stale = html(LoadGate, { status: { loaded: true, error: 'locked' }, what: 'work', children: text('rows') })
    expect(stale).toContain('Could not refresh work')
    expect(stale).toContain('rows')
  })
})

test('WordDiff marks what was taken out and put in', () => {
  const out = html(WordDiff, { before: 'the quick fox', after: 'the slow fox' })
  expect(out).toContain('<del>quick</del>')
  expect(out).toContain('<ins>slow</ins>')
  expect(out).toContain('aria-label="Word diff: 1 words out, 1 in"')
  expect(html(WordDiff, { before: 'same', after: 'same' })).toContain('no change ·')
})

describe('Bloom', () => {
  const items = [
    { key: 'home', label: 'Home', href: '/', dot: true },
    { key: 'tasks', label: 'Tasks', href: '/tasks', current: true },
    { key: 'more', label: 'More', href: '/more', more: true },
  ]

  test('a mark that names what it does, and one link per petal, inert while closed', () => {
    const out = html(Bloom, { items })
    expect(out).toContain('aria-label="Navigate"')
    expect(out).toContain('aria-expanded="false"')
    expect(out.match(/<a /g)).toHaveLength(3)
    expect(out.match(/ inert/g)).toHaveLength(3)
    expect(out).toContain('aria-current="page"')
    expect(out).toMatch(/class="petal[^"]* more/)
    expect(out).toContain('>home<')
  })

  test('open, the petals are links; the mark carries the dot only when told', () => {
    const open = html(Bloom, { items, open: true, dot: true })
    expect(open).toContain('aria-expanded="true"')
    expect(open).not.toContain(' inert')
    expect(open.match(/class="dot/g)).toHaveLength(2)
    expect(html(Bloom, { items }).match(/class="dot/g)).toHaveLength(1)
  })

  test('a left-hand mark is marked for the mirrored layout', () => {
    expect(html(Bloom, { items, side: 'left' })).toMatch(/class="tr-bloom[^"]* left/)
    expect(html(Bloom, { items })).not.toMatch(/class="tr-bloom[^"]* left/)
  })
})

describe('Segmented counts', () => {
  test("an option's count follows its label, amber only when it waits on the operator", () => {
    const out = html(Segmented, {
      options: [
        { value: 'a', label: 'Open', count: 3 },
        { value: 'b', label: 'Waiting', count: 2, wait: true },
        { value: 'c', label: 'All' },
      ],
      value: 'a',
      label: 'Sections',
      onchange: () => {},
    })
    expect(out).toContain('Open<span class="n">3</span>')
    expect(out).toContain('Waiting<span class="n wait">2</span>')
    expect(out).toMatch(/>All<\/button>/)
  })
})

describe('SectionNav', () => {
  test('a compact segmented choice in a .secnav, with anything after it on the same line', () => {
    const out = html(SectionNav, {
      sections: [
        { value: 'docs', label: 'Documents', count: 4 },
        { value: 'review', label: 'Review', count: 1, wait: true },
      ],
      value: 'docs',
      label: 'Sections',
      onchange: () => {},
      children: text('filter'),
    })
    expect(out).toMatch(/^<nav class="secnav" aria-label="Sections"><div class="segmented compact" role="radiogroup"/)
    expect(out).toContain('<span class="n wait">1</span>')
    expect(out.indexOf('</div>')).toBeLessThan(out.indexOf('<span>filter</span>'))
  })
})

describe('Card', () => {
  test('a .card with its title, scope and actions; a tone is the bar and wash', () => {
    const out = html(Card, { title: 'Nodes', scope: 'every node', actions: text('act'), children: text('body') })
    expect(out).toMatch(/^<section class="card tcard ">/)
    expect(out).toContain('<h3>Nodes<small class="applies">every node</small></h3>')
    expect(out).toContain('<div class="actions"><span>act</span></div>')
    expect(out).toContain('<span>body</span>')
    expect(html(Card, { title: 'Access', tone: 'run' })).toMatch(/^<section class="card tcard tone-run">/)
  })

  test("shows its own scope only where it differs from the page's CARD_SCOPE", () => {
    const context = new Map([[CARD_SCOPE, () => 'this device']])
    const read = (props: Record<string, unknown>) =>
      render(Card as never, { props, context } as never).body.replace(/<!--[^>]*-->/g, '').replace(/ svelte-[a-z0-9]+/g, '')
    expect(read({ title: 'A' })).not.toContain('class="applies"')
    expect(read({ title: 'A', scope: 'this device' })).not.toContain('class="applies"')
    expect(read({ title: 'A', scope: 'every node' })).toContain('<small class="applies">every node</small>')
  })

  test('a note is the help beside the title', () => {
    expect(html(Card, { title: 'Nodes', note: 'What a node is.' })).toContain('aria-label="About Nodes"')
  })
})

describe('Help', () => {
  test('a closed "?" button labelled for what it explains', () => {
    const out = html(Help, { label: 'About grants', children: text('Grants are…') })
    expect(out).toMatch(/<button[^>]*type="button"[^>]*aria-label="About grants"[^>]*aria-expanded="false"/)
    expect(out).not.toContain('Grants are…')
  })
})
