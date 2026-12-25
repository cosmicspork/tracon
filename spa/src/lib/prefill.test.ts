import { expect, test } from 'bun:test'
import { httpsUrl, parsePrefill } from './prefill'

const link = (o: Record<string, string>) => `#${new URLSearchParams(o)}`

test('a link fills in the prompt, its title first, the repository and where it came from', () => {
  expect(
    parsePrefill(
      link({
        title: 'Fix the invoice total',
        prompt: 'It is rounded twice.\nSee the attached case.',
        repository: 'https://github.com/acme/invoices.git',
        origin: 'https://board.example.com/items/42',
      }),
    ),
  ).toEqual({
    prompt: 'Fix the invoice total\n\nIt is rounded twice.\nSee the attached case.',
    repository: 'github.com/acme/invoices',
    origin: 'https://board.example.com/items/42',
  })
})

test('a title the prompt opens with is not said twice, and a title alone is the prompt', () => {
  expect(parsePrefill(link({ title: 'Fix it', prompt: 'Fix it\n\nplease' }))?.prompt).toBe('Fix it\n\nplease')
  expect(parsePrefill(link({ title: 'Fix it' }))?.prompt).toBe('Fix it')
})

test('an address with nothing to fill in is not a prefill', () => {
  for (const hash of ['', '#', '#somewhere', '#home-confirm=1&op=x', link({ prompt: '  ' }), link({ origin: 'https://a.example/' })])
    expect(parsePrefill(hash)).toBeNull()
})

test('an origin is an https address with no sign-in in it, or left out', () => {
  for (const bad of ['http://a.example/', 'javascript:alert(1)', 'data:text/html,x', 'https://me:pw@a.example/', '/items/1', ''])
    expect(parsePrefill(link({ prompt: 'x', origin: bad }))?.origin).toBeNull()
  expect(httpsUrl(' https://a.example/x ')).toBe('https://a.example/x')
})

test('a repository is one on a forge, never a path on the node', () => {
  for (const bad of ['/etc', '~/work/app', 'file:///etc', 'app'])
    expect(parsePrefill(link({ prompt: 'x', repository: bad }))?.repository).toBeNull()
})

test('characters that hide or reorder text are taken out', () => {
  const hidden = `do\u202e this${'\u{e0041}'}\u200b now\u0007\r\nplease`
  expect(parsePrefill(link({ prompt: hidden }))?.prompt).toBe('do this now\nplease')
})
