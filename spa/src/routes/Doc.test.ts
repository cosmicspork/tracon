import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'

// The document page's markup, read as source.
const page = readFileSync(new URL('./Doc.svelte', import.meta.url), 'utf8')
const markup = page.slice(page.indexOf('</script>'))

test('one click on Delete sends nothing: it only asks', () => {
  const first = markup.match(/<button class="lnk d"[^\n]*>Delete<\/button>/)
  expect(first).not.toBeNull()
  expect(first![0]).toContain('onclick={() => (confirmingDelete = true)}')
  expect(first![0]).not.toContain('remove')
  // The confirming control, shown only while asking, is the one that sends.
  const asking = markup.slice(markup.indexOf('{#if confirmingDelete}'), markup.indexOf('{:else if doc}'))
  expect(asking).toContain('onclick={remove}')
})

test('Replace bundle is offered once', () => {
  expect(markup.match(/>Replace bundle</g)?.length).toBe(1)
})

test('a phone keeps the actions of a document that exists', () => {
  const head = markup.slice(markup.indexOf('<div class="phead">'), markup.indexOf('{#if error && !editing}'))
  expect(head).toContain('(doc || !surface.phone)')
})
