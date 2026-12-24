import { expect, test } from 'bun:test'
import { providerOf, searchModels, searchStatus, whereTo, type ChannelEmbedding } from './channel-search'

const base: ChannelEmbedding = {
  choice: null,
  model: null,
  sent_to: null,
  indexed: 0,
  chunks: 0,
  error: null,
  node_model: null,
  providers: [
    { name: 'local', host: '127.0.0.1', this_machine: true, models: ['bge-m3'] },
    { name: 'openai', host: 'api.openai.com', this_machine: false, models: [] },
  ],
}

test('a typed model stays in the list although no provider names it', () => {
  expect(searchModels(base)).toEqual(['local/bge-m3'])
  expect(searchModels({ ...base, choice: 'off' })).toEqual(['local/bge-m3'])
  expect(searchModels({ ...base, choice: 'local/bge-m3' })).toEqual(['local/bge-m3'])
  expect(searchModels({ ...base, choice: 'openai/typed' })).toEqual(['openai/typed', 'local/bge-m3'])
})

test('where the text goes is told apart', () => {
  expect(whereTo(providerOf(base, 'local/bge-m3')!)).toBe('stays on this machine (127.0.0.1)')
  expect(whereTo(providerOf(base, 'openai/typed')!)).toBe('is sent to api.openai.com')
  expect(providerOf(base, 'elsewhere/x')).toBeNull()
})

test('the status says how far it is, and why it is not working', () => {
  expect(searchStatus(base)).toEqual({ tone: 'off', text: 'By keyword only' })
  const on = { ...base, model: 'local/bge-m3', chunks: 3 }
  expect(searchStatus({ ...on, indexed: 1 })).toEqual({ tone: 'run', text: '1 of 3 chunks indexed' })
  expect(searchStatus({ ...on, indexed: 3 }).tone).toBe('ok')
  expect(searchStatus({ ...on, error: 'this node has no provider named `x`' })).toEqual({
    tone: 'wait',
    text: 'By keyword only: this node has no provider named `x`',
  })
})
