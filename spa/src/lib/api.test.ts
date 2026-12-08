import { afterEach, describe, expect, test } from 'bun:test'

import { answerBody, api, ApiError, call, failureText, savedContextExportHref } from './api'

const cloudflare504 = `<!DOCTYPE html>
<!--[if lt IE 7]> <html class="no-js ie6 oldie" lang="en-US"> <![endif]-->
<html class="no-js" lang="en-US">
<head><title>0x69.xyz | 504: Gateway time-out</title></head>
<body><h1>Gateway time-out</h1><script>(function(){})()</script></body>
</html>`

describe('failureText', () => {
  test('names a proxy error page by its title instead of dumping its HTML', () => {
    const text = failureText(504, 'Gateway Timeout', cloudflare504)
    expect(text).toBe('the node did not answer (0x69.xyz | 504: Gateway time-out); try again in a moment')
  })

  test('falls back to the status for a page without a title', () => {
    expect(failureText(502, 'Bad Gateway', '<html><body>down</body></html>')).toBe(
      'the node did not answer (502 Bad Gateway); try again in a moment',
    )
  })

  test("keeps a plain-text refusal as the node wrote it", () => {
    expect(failureText(400, 'Bad Request', 'Failed to parse the request body as JSON')).toBe(
      'Failed to parse the request body as JSON',
    )
  })

  test('says the status for an empty body', () => {
    expect(failureText(503, 'Service Unavailable', '')).toBe('503 Service Unavailable')
  })
})

describe('call', () => {
  const realFetch = globalThis.fetch
  afterEach(() => {
    globalThis.fetch = realFetch
  })

  test('a 504 page from a proxy becomes a short error', async () => {
    globalThis.fetch = (async () =>
      new Response(cloudflare504, { status: 504, statusText: 'Gateway Timeout', headers: { 'content-type': 'text/html' } })) as unknown as typeof fetch
    const err = (await call('POST', '/api/reviews/r1/approve').catch((e: unknown) => e)) as ApiError
    expect(err).toBeInstanceOf(ApiError)
    expect(err.status).toBe(504)
    expect(err.message).not.toContain('<')
    expect(err.message).toContain('504: Gateway time-out')
  })
})

describe('prompt', () => {
  const realFetch = globalThis.fetch
  afterEach(() => {
    globalThis.fetch = realFetch
  })

  test('carries its attachments beside the text, and only when there are some', async () => {
    const bodies: unknown[] = []
    globalThis.fetch = (async (_url: string, init: RequestInit) => {
      bodies.push(JSON.parse(String(init.body)))
      return new Response(JSON.stringify({ queued: false }), { status: 202, headers: { 'content-type': 'application/json' } })
    }) as unknown as typeof fetch
    await api.prompt('s1', 'look', [{ name: 'shot.png', type: 'image/png', data: 'iVBORw==' }])
    await api.prompt('s1', 'plain')
    await api.ask('s1', 'again', [{ name: 'run.log', type: 'text/plain', data: 'eA==' }])
    expect(bodies).toEqual([
      { text: 'look', attachments: [{ name: 'shot.png', type: 'image/png', data: 'iVBORw==' }] },
      { text: 'plain' },
      { text: 'again', attachments: [{ name: 'run.log', type: 'text/plain', data: 'eA==' }] },
    ])
  })
})

describe('operatorIssue', () => {
  const realFetch = globalThis.fetch
  afterEach(() => {
    globalThis.fetch = realFetch
  })

  test('reads a draft here, or through the peer that holds it', async () => {
    const urls: string[] = []
    globalThis.fetch = (async (url: string) => {
      urls.push(url)
      return new Response(JSON.stringify({ issue: { id: 'd 1' } }), { status: 200, headers: { 'content-type': 'application/json' } })
    }) as unknown as typeof fetch
    expect((await api.operatorIssue('d 1')).id).toBe('d 1')
    await api.operatorIssue('d 1', 'peer1')
    expect(urls).toEqual(['/api/operator/issues/d%201', '/api/nodes/peer1/admin/operator/issues/d%201'])
  })
})

test('an answer names the arguments and the preview it was read with', () => {
  expect(answerBody('allow_once', undefined, { argumentsHash: 'a', previewHash: 'p' })).toMatchObject({
    option_id: 'allow_once',
    arguments_hash: 'a',
    preview_hash: 'p',
  })
  // Absent, it is left out of the JSON the node reads.
  expect(JSON.parse(JSON.stringify(answerBody('reject_once', undefined, {})))).toEqual({ option_id: 'reject_once' })
})

describe('saved contexts', () => {
  const realFetch = globalThis.fetch
  afterEach(() => {
    globalThis.fetch = realFetch
  })

  test('one is read from the session, and exported from its own address', async () => {
    let asked = ''
    globalThis.fetch = (async (url: string) => {
      asked = url
      return new Response(JSON.stringify({ manifest: { index: 2 }, conversation: '# Conversation', files: [] }), {
        status: 200,
        headers: { 'content-type': 'application/json' },
      })
    }) as unknown as typeof fetch
    const saved = await api.savedContext('s1', 2)
    expect(asked).toBe('/api/sessions/s1/saved/2')
    expect(saved.conversation).toBe('# Conversation')
    expect(savedContextExportHref('s 1', 2)).toBe('/api/sessions/s%201/saved/2/export')
  })
})
