// The composer's bar in a real Chromium: on a desktop the segments sit in
// one row with drawn arrows between them and a label that shows on focus; on
// a phone they wrap as pills inside the box, the labels and the usage
// segment go, and Start is a round button. Skipped when there is no browser
// to drive; set TRACON_CHROMIUM to point at one. In CI a missing browser
// fails instead.

import { afterAll, expect, setDefaultTimeout, test } from 'bun:test'
import { readFileSync } from 'node:fs'

import { chromium, type Browser } from 'playwright-core'
import { appCss } from '../lib/app-css'

const css = appCss()
// The component's own rules, unscoped: the markup below carries the same
// classes, so they match it as they match the mounted component.
const composerCss = /<style>([\s\S]*?)<\/style>/.exec(
  readFileSync(new URL('./Composer.svelte', import.meta.url), 'utf8'),
)![1]

async function launch(): Promise<Browser | null> {
  const tries = [process.env.TRACON_CHROMIUM ? { executablePath: process.env.TRACON_CHROMIUM } : {}, { channel: 'chrome' }]
  for (const t of tries) {
    try {
      return await chromium.launch(t)
    } catch {
      /* the next place a browser might be */
    }
  }
  return null
}

const browser = await launch()
if (!browser && process.env.CI) throw new Error('Composer.test.ts: no Chromium launched in CI; set TRACON_CHROMIUM or install Chrome')
afterAll(() => browser?.close())
setDefaultTimeout(20000)

const seg = (key: string, value: string, extra = '') =>
  `<button type="button" class="seg ${extra}" data-seg="${key}" aria-label="${key}: ${value}"><span class="tag">${key}</span><span class="ic">*</span><span class="val">${value}</span></button><span class="pl"><i></i></span>`

const markup =
  `<form class="cmp"><div class="cbox"><textarea class="cta"></textarea><div class="bar"><div class="segrow">` +
  `<div class="segs">${seg('channel', 'personal', 'first lead')}${seg('runner', 'work-pod')}${seg('model', 'opus')}${seg('mode', 'session')}` +
  `${seg('repo', 'github.com/op/a-rather-long-repository-name')}${seg('branch', 'new branch')}</div>` +
  `<div class="segs right"><span class="pl r"><i></i></span><span class="seg static" data-seg="usage"><span class="tag">today</span><span class="val">412k/4M</span></span>` +
  `<span class="pl r"><i></i></span><button type="button" class="seg last" data-seg="budget"><span class="tag">budget</span><span class="val">no cap</span></button></div>` +
  `</div><button class="go" type="submit"><span class="gl">Start</span><span class="k">↵</span><span class="gs">></span></button></div></div></form>`

async function look(width: number) {
  const page = await browser!.newPage({ viewport: { width, height: 600 } })
  await page.setContent(
    `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width">` +
      `<style>${css}</style><style>${composerCss}</style><body style="margin:0;padding:0 16px">${markup}</body>`,
  )
  return page
}

test.skipIf(!browser)('on a phone the segments wrap inside the box as pills, and Start is round', async () => {
  const page = await look(390)
  const out = await page.evaluate(() => {
    const box = document.querySelector('.cbox')!.getBoundingClientRect()
    const segs = [...document.querySelectorAll<HTMLElement>('.seg')].filter((s) => getComputedStyle(s).display !== 'none')
    const go = document.querySelector('.go')!.getBoundingClientRect()
    return {
      overflow: document.documentElement.scrollWidth > window.innerWidth,
      inside: segs.every((s) => {
        const r = s.getBoundingClientRect()
        return r.left >= box.left && r.right <= box.right
      }),
      rows: new Set(segs.map((s) => Math.round(s.getBoundingClientRect().top))).size,
      usage: getComputedStyle(document.querySelector('[data-seg=usage]')!).display,
      arrows: getComputedStyle(document.querySelector('.pl')!).display,
      tag: getComputedStyle(document.querySelector('.tag')!).display,
      go: { w: Math.round(go.width), h: Math.round(go.height), label: getComputedStyle(document.querySelector('.go .gl')!).display },
    }
  })
  await page.close()
  expect(out.overflow).toBe(false)
  expect(out.inside).toBe(true)
  expect(out.rows).toBeGreaterThan(1)
  expect(out.usage).toBe('none')
  expect(out.arrows).toBe('none')
  expect(out.tag).toBe('none')
  expect(out.go).toEqual({ w: 40, h: 40, label: 'none' })
})

test.skipIf(!browser)('on a desktop the bar is one row with drawn arrows, and a focused segment shows its label', async () => {
  const page = await look(1280)
  const before = await page.evaluate(() => getComputedStyle(document.querySelector('[data-seg=model] .tag')!).opacity)
  await page.focus('[data-seg=model]')
  await page.waitForTimeout(200)
  const out = await page.evaluate(() => {
    const left = [...document.querySelectorAll<HTMLElement>('.segs:not(.right) .seg')]
    return {
      rows: new Set(left.map((s) => Math.round(s.getBoundingClientRect().top))).size,
      arrow: getComputedStyle(document.querySelector('.pl > i')!).clipPath,
      tag: getComputedStyle(document.querySelector('[data-seg=model] .tag')!).opacity,
      ring: getComputedStyle(document.querySelector('[data-seg=model]')!).boxShadow,
    }
  })
  await page.close()
  expect(before).toBe('0')
  expect(out.rows).toBe(1)
  expect(out.arrow).toContain('polygon')
  expect(out.tag).toBe('1')
  expect(out.ring).toContain('inset')
})

// #1578: the button names its action whatever stops it; the reason is shown
// where the problem is and describes the button.
import { startBlock, startLabel } from '../lib/composerStart'

const free = { offline: false, atCeiling: false, hasRepo: true, coordinator: false, notWorkable: null, prepBlocked: null }
const plain = { busy: false, scheduling: false, item: false, coordinator: false, phase: 'execute', structured: false }

test('the label names the action, never a reason it is disabled', () => {
  expect(startLabel(plain)).toBe('Start')
  expect(startLabel({ ...plain, busy: true })).toBe('Starting…')
  expect(startLabel({ ...plain, scheduling: true })).toBe('Save schedule')
  expect(startLabel({ ...plain, item: true })).toBe('Start execute')
  expect(startLabel({ ...plain, structured: true })).toBe('Plan it')
})

test('each disabled reason says where it is shown, for aria-describedby and the title', () => {
  expect(startBlock(free)).toBeNull()
  expect(startBlock({ ...free, hasRepo: false })).toEqual({ on: 'repo', text: 'Choose a repository' })
  expect(startBlock({ ...free, hasRepo: false, coordinator: true })).toBeNull()
  expect(startBlock({ ...free, notWorkable: 'no clone' })).toEqual({ on: 'repo', text: 'Cannot run here: no clone' })
  expect(startBlock({ ...free, prepBlocked: 'needs arm64' })).toEqual({ on: 'prepare', text: 'Cannot prepare: needs arm64' })
  expect(startBlock({ ...free, atCeiling: true })?.on).toBe('ceiling')
  expect(startBlock({ ...free, offline: true, atCeiling: true })?.on).toBe('offline')
})
