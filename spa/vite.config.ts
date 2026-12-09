import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { svelte } from '@sveltejs/vite-plugin-svelte'
import { defineConfig, searchForWorkspaceRoot, type Plugin, type PluginOption } from 'vite'
import { durations } from './fixtures/durations.mjs'

// `TRACON_FIXTURES=1 bun run dev` serves the interface against canned state
// instead of a node: fixtures/api.json keyed by path, `*` matching one
// segment, and every small *_ms value applied as an offset from now. This is
// how the README's screenshots are taken (scripts/screenshots.mjs) — no
// boundary, no hub, no credentials.
/** A request's fixture: `METHOD /path`, or `/path` for any method, exact
 *  first, then with `*` matching one segment. */
function lookup(table: Record<string, unknown>, method: string, url: string): unknown {
  const segs = url.split('/')
  let wild: unknown
  for (const [key, body] of Object.entries(table)) {
    const m = /^([A-Z]+) (.*)$/.exec(key)
    const [keyMethod, path] = m ? [m[1], m[2]] : [method, key]
    if (keyMethod !== method) continue
    if (path === url) return body
    const ps = path.split('/')
    if (wild === undefined && ps.length === segs.length && ps.every((p, i) => p === '*' || p === segs[i])) wild = body
  }
  return wild
}

const fixtures = (): Plugin => ({
  name: 'tracon-fixtures',
  apply: 'serve',
  configureServer(server) {
    const table = JSON.parse(
      readFileSync(fileURLToPath(new URL('./fixtures/api.json', import.meta.url)), 'utf8'),
    ) as Record<string, unknown>
    const stamp = (v: unknown): unknown => {
      if (Array.isArray(v)) return v.map(stamp)
      if (v !== null && typeof v === 'object') {
        return Object.fromEntries(
          Object.entries(v as Record<string, unknown>).map(([k, val]) => [
            k,
            k.endsWith('_ms') && !durations.has(k) && typeof val === 'number' && Math.abs(val) < 1e12
              ? Date.now() + val
              : stamp(val),
          ]),
        )
      }
      return v
    }
    server.middlewares.use((req, res, next) => {
      const url = (req.url ?? '').split('?')[0]
      if (!url.startsWith('/api/')) return next()
      if (url === '/api/stream') {
        res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' })
        res.write(':\n\n')
        return // held open; the store needs the connection, not events
      }
      const body = lookup(table, req.method ?? 'GET', url)
      if (body === undefined) {
        res.writeHead(404, { 'content-type': 'application/json' })
        res.end(JSON.stringify({ error: { code: 404, message: `no fixture for ${url}` } }))
        return
      }
      res.writeHead(200, { 'content-type': 'application/json' })
      res.end(JSON.stringify(stamp(body)))
    })
  },
})

const fixtureMode = Boolean(process.env.TRACON_FIXTURES)

// The release this bundle belongs to, so a page left open across a node
// upgrade can tell it is running the previous interface. Empty when built
// without the workspace manifest; the page then never claims to be stale.
// Fixture mode pins it to the release the fixtures' node reports, so the
// audit's states do not all turn stale when the version is bumped.
const FIXTURE_RELEASE = '0.29.0'
const appVersion = fixtureMode
  ? FIXTURE_RELEASE
  : (() => {
      try {
        const manifest = readFileSync(fileURLToPath(new URL('../Cargo.toml', import.meta.url)), 'utf8')
        return /\[workspace\.package\][^[]*?\bversion\s*=\s*"([^"]+)"/.exec(manifest)?.[1] ?? ''
      } catch {
        return ''
      }
    })()

// Which build of that release: the commit, unless it is the release's own
// tag, by the same rule as the node's build.rs. Empty for a release and
// without git. Written into dist/build-id as well, where the node embeds it
// and reports it, so a page can tell whether the node now serves another one.
const appBuild = (() => {
  if (fixtureMode || !appVersion) return ''
  const git = (...args: string[]) => {
    try {
      return execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim()
    } catch {
      return ''
    }
  }
  if (git('tag', '--points-at', 'HEAD').split('\n').includes(`v${appVersion}`)) return ''
  return git('rev-parse', '--short=12', 'HEAD')
})()

const buildId = (): Plugin => ({
  name: 'tracon-build-id',
  apply: 'build',
  generateBundle() {
    this.emitFile({ type: 'asset', fileName: 'build-id', source: `${appBuild}\n` })
  },
})

// @tracon/ui (packages/ui): the tokens, base styles and theme module this
// interface shares with plugin pages, taken from the workspace's own copy.
const ui = fileURLToPath(new URL('../packages/ui/', import.meta.url))

export default defineConfig({
  resolve: {
    alias: [
      { find: /^@tracon\/ui$/, replacement: `${ui}theme.ts` },
      { find: /^@tracon\/ui\/svelte$/, replacement: `${ui}svelte/index.js` },
      { find: /^@tracon\/ui\//, replacement: ui },
    ],
    // The package's components are compiled here, against this interface's
    // own Svelte, even where packages/ui has one installed for its tests.
    dedupe: ['svelte'],
  },
  define: { __TRACON_VERSION__: JSON.stringify(appVersion), __TRACON_BUILD__: JSON.stringify(appBuild) },
  plugins: [svelte(), buildId(), fixtureMode ? fixtures() : undefined].filter(Boolean) as PluginOption[],
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    sourcemap: false,
    // setup.html is what the desktop app opens on from its own bundle, before
    // a node exists to serve the interface.
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL('./index.html', import.meta.url)),
        setup: fileURLToPath(new URL('./setup.html', import.meta.url)),
      },
    },
  },
  server: {
    // The generated-name word lists live with the node's copy in proto/, which
    // both sides embed; the dev server may serve that one file from outside.
    fs: { allow: [searchForWorkspaceRoot(process.cwd()), ui, fileURLToPath(new URL('../proto/src/names-v1.json', import.meta.url))] },
    ...(fixtureMode
      ? {}
      : {
          proxy: {
            '/api': { target: 'http://127.0.0.1:7420', changeOrigin: false },
          },
        }),
  },
})
