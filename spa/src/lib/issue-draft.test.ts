import { describe, expect, test } from 'bun:test'
import { attachments, draftHref, draftMarker, draftSummary, outgoingBody } from './issue-draft'

const issue = {
  id: '01a25213-fb9e-7ff0-b3f9-a378ea3bb342',
  body: '## Expected behavior\n\nIt works.',
  attachments_json: JSON.stringify([{ name: 'log.txt', content: 'line 1\nline 2' }]),
}

describe('issue drafts', () => {
  test('the outgoing body is byte for byte what publication sends', () => {
    expect(outgoingBody(issue)).toBe(
      '## Expected behavior\n\nIt works.\n\n## Inspectable attachments\n\n```json\n[\n  {\n    "name": "log.txt",\n    "content": "line 1\\nline 2"\n  }\n]\n```\n\n<!-- tracon-issue-draft:01a25213-fb9e-7ff0-b3f9-a378ea3bb342 -->',
    )
    expect(outgoingBody(issue).endsWith(draftMarker(issue))).toBe(true)
  })

  test('attachments that do not parse are none', () => {
    expect(attachments({ attachments_json: 'not json' })).toEqual([])
    expect(attachments({ attachments_json: '{"name":"x"}' })).toEqual([])
    expect(outgoingBody({ ...issue, attachments_json: '' })).toContain('```json\n[]\n```')
  })

  test('the row says where it publishes, its length and attachments, never the body', () => {
    const long = { ...issue, body: Array.from({ length: 64 }, (_, i) => `line ${i}`).join('\n') }
    const summary = draftSummary(long)
    expect(summary).toEqual(['→ cosmicspork/tracon', '64 lines', '1 attachment'])
    expect(summary.join(' ')).not.toContain('line 3')
    expect(draftHref(issue)).toBe('/issue-drafts/01a25213-fb9e-7ff0-b3f9-a378ea3bb342')
  })
})
