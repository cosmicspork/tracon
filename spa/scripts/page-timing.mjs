// How long each screen takes on a running node, as a browser opening it cold
// sees it. It only reads: every page is a fresh GET in headless Chromium, and
// nothing on it is clicked.
//
//   cd spa && bun scripts/page-timing.mjs [--node http://127.0.0.1:7420]
//     [--runs 3] [--pages /,/reviews,/reviews/<id>] [--json FILE] [--dist dist]
//
// --dist serves the interface from a local build (`bun run build`) in place of
// the one the node embeds, on the node's own origin, while every /api request
// still goes to the node: a change to the interface is timed against real
// data before it is released.
//
// Without --pages it opens each list screen, then the first review, session,
// task and document those lists link to. For each page it prints the median
// of the runs:
//
//   ready  when the screen (<main>, not the navigation) last changed before
//          the page went quiet: what it shows is there
//   quiet  when no /api request had been in flight for 750ms, the event
//          stream left out
//   fcp    first contentful paint
//
// and the three slowest /api calls with how long each took. A call through
// /api/nodes/<id>/ is another node answering, so a slow one there is that
// node or the way to it, not this one.
//
// A node that asks for sign-in (not the loopback interface) shows its login
// page instead of a screen; the script says so and stops.
//
// TRACON_CHROMIUM names a Chromium binary when playwright-core has not
// downloaded its own, as for scripts/ui-audit.mjs.

import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { extname, join, resolve } from 'node:path'
import { chromium } from 'playwright-core'

const args = process.argv.slice(2)
const flag = (name, fallback) => {
  const at = args.indexOf(`--${name}`)
  return at >= 0 && at + 1 < args.length ? args[at + 1] : fallback
}
const node = flag('node', 'http://127.0.0.1:7420').replace(/\/$/, '')
const runs = Math.max(1, Number(flag('runs', '3')))
const json = flag('json', null)
const dist = flag('dist', null) && resolve(flag('dist', null))
const TYPES = { '.js': 'text/javascript', '.css': 'text/css', '.html': 'text/html', '.svg': 'image/svg+xml', '.woff2': 'font/woff2', '.json': 'application/json', '.webmanifest': 'application/manifest+json', '.png': 'image/png' }
const LISTS = ['/', '/reviews', '/sessions', '/tasks', '/docs', '/memories', '/schedules', '/plugins', '/usage', '/settings']
const DETAILS = [/^\/reviews\/[^/?#]+$/, /^\/sessions\/[^/?#]+$/, /^\/tasks\/[^/?#]+$/, /^\/docs\/[^/]+\/[^/?#]+$/]
const QUIET_MS = 750
const LIMIT_MS = 30_000

const browser = await chromium.launch({
  ...(process.env.TRACON_CHROMIUM ? { executablePath: process.env.TRACON_CHROMIUM } : {}),
  args: ['--no-sandbox'],
})

async function open(path) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  await context.addInitScript(() => {
    window.__lastChange = 0
    // Only the screen itself: the navigation's counts arrive on their own time.
    const inMain = (n) => {
      const el = n.nodeType === 1 ? n : n.parentElement
      return el && (el.closest('main') || el.querySelector('main'))
    }
    new MutationObserver((records) => {
      if (records.some((r) => inMain(r.target))) window.__lastChange = performance.now()
    }).observe(document, {
      subtree: true,
      childList: true,
      characterData: true,
    })
  })
  const page = await context.newPage()
  if (dist) {
    await page.route(
      (url) => url.origin === node && !url.pathname.startsWith('/api/'),
      (route) => {
        const path = new URL(route.request().url()).pathname
        const file = join(dist, path)
        const found = path !== '/' && file.startsWith(dist) && existsSync(file)
        const served = found ? file : join(dist, 'index.html')
        route.fulfill({ body: readFileSync(served), contentType: TYPES[extname(served)] ?? 'application/octet-stream' })
      },
    )
  }
  const inFlight = new Map()
  const calls = []
  let last = Date.now()
  const t0 = Date.now()
  page.on('request', (r) => {
    const url = new URL(r.url())
    if (!url.pathname.startsWith('/api/') || url.pathname === '/api/stream') return
    inFlight.set(r, Date.now())
    last = Date.now()
  })
  const settle = (r) => {
    const started = inFlight.get(r)
    if (started === undefined) return
    inFlight.delete(r)
    last = Date.now()
    const url = new URL(r.url())
    calls.push({ api: url.pathname.replace(/[0-9a-f]{64}/g, (id) => id.slice(0, 8)), ms: last - started })
  }
  page.on('requestfinished', settle)
  page.on('requestfailed', settle)
  await page.goto(node + path, { waitUntil: 'domcontentloaded' })
  while ((inFlight.size || Date.now() - last < QUIET_MS) && Date.now() - t0 < LIMIT_MS) await page.waitForTimeout(25)
  const seen = await page.evaluate(() => ({
    fcp: performance.getEntriesByName('first-contentful-paint')[0]?.startTime ?? null,
    ready: window.__lastChange,
    login: !document.querySelector('main'),
    links: [...document.querySelectorAll('a[href^="/"]')].map((a) => a.getAttribute('href')),
  }))
  await context.close()
  calls.sort((a, b) => b.ms - a.ms)
  return {
    path,
    ready: Math.round(seen.ready),
    quiet: last - t0,
    fcp: seen.fcp === null ? null : Math.round(seen.fcp),
    calls: calls.length,
    slowest: calls.slice(0, 3),
    timedOut: Date.now() - t0 >= LIMIT_MS,
    login: seen.login,
    links: seen.links,
  }
}

const median = (xs, key) => [...xs].sort((a, b) => a[key] - b[key])[Math.floor(xs.length / 2)]
const pad = (v, n) => String(v ?? '–').padStart(n)
const results = []
async function measure(path) {
  const all = []
  for (let i = 0; i < runs; i++) all.push(await open(path))
  const m = { ...median(all, 'quiet'), ready: median(all, 'ready').ready, fcp: median(all, 'fcp').fcp }
  if (m.login) {
    console.error(`${node}${path} asked for sign-in; run this against the loopback interface.`)
    await browser.close()
    process.exit(1)
  }
  results.push(m)
  console.log(`${pad(m.ready, 6)}ms ready ${pad(m.quiet, 6)}ms quiet ${pad(m.fcp, 5)}ms fcp ${pad(m.calls, 3)} calls  ${path}${m.timedOut ? '  (never quiet)' : ''}`)
  for (const c of m.slowest) console.log(`${pad(c.ms, 26)}ms ${c.api}`)
  return m
}

const asked = flag('pages', null)
if (asked) {
  for (const path of asked.split(',')) await measure(path)
} else {
  const linked = []
  for (const path of LISTS) linked.push(...(await measure(path)).links)
  for (const pattern of DETAILS) {
    const path = linked.find((href) => pattern.test(href ?? ''))
    if (path) await measure(path)
  }
}
await browser.close()
if (json) writeFileSync(json, JSON.stringify(results.map(({ links, login, ...r }) => r), null, 2) + '\n')
