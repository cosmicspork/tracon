import { expect, test } from 'bun:test'
import { contextOf, countModels, NO_KEY, onLoopback, type LocalServer } from './local-server'

const server = (over: Partial<LocalServer> = {}): LocalServer => ({
  upstream: 'http://127.0.0.1:9931',
  name: 'llama-cpp',
  models: [],
  embeddings: [],
  needs_key: false,
  error: null,
  provider: null,
  ...over,
})

test('a server says how many models it lists, and which are left out of sessions', () => {
  const m = { id: 'a', context: null }
  expect(countModels(server())).toBe('no models')
  expect(countModels(server({ models: [m] }))).toBe('1 model')
  expect(countModels(server({ models: [m, m], embeddings: ['e'] }))).toBe('2 models · 1 for embeddings')
})

test('a model with no context says it is unknown', () => {
  expect(contextOf({ context: null })).toBe('context unknown')
  expect(contextOf({ context: 32768 })).toContain('context')
})

test('only this machine is loopback', () => {
  for (const url of ['http://127.0.0.1:9931', 'http://localhost:1234', 'http://[::1]:8080']) expect(onLoopback(url)).toBe(true)
  for (const url of ['http://192.168.1.20:9931', 'https://127.example.com', 'not a url']) expect(onLoopback(url)).toBe(false)
})

test('the placeholder key is the one the node knows', async () => {
  const node = await Bun.file(new URL('../../../node/src/local_server.rs', import.meta.url)).text()
  expect(node).toContain(`pub const NO_KEY: &str = "${NO_KEY}";`)
})
