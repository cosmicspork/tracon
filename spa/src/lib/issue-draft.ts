// An issue draft an agent wrote for the operator to publish: what it carries
// beside its body, the exact text publication sends, and the summary its row
// in the queue shows. The row never holds the body; the draft's own page
// (`/issue-drafts/:id`) reads it.

import type { OperatorIssue } from './types'

export interface IssueAttachment {
  name: string
  content: string
}

/** Where every draft publishes. */
export const ISSUE_REPO = 'cosmicspork/tracon'

/** The draft's inspectable attachments; none when they do not parse. */
export function attachments(issue: Pick<OperatorIssue, 'attachments_json'>): IssueAttachment[] {
  try {
    const parsed = JSON.parse(issue.attachments_json)
    return Array.isArray(parsed) ? (parsed as IssueAttachment[]) : []
  } catch {
    return []
  }
}

/** The exact body publication sends: the agent's Markdown, the attachments
 *  as JSON, and the marker a retry searches for. Byte for byte what the node
 *  publishes. */
export function outgoingBody(issue: Pick<OperatorIssue, 'id' | 'body' | 'attachments_json'>): string {
  return `${issue.body}\n\n## Inspectable attachments\n\n\`\`\`json\n${JSON.stringify(attachments(issue), null, 2)}\n\`\`\`\n\n<!-- tracon-issue-draft:${issue.id} -->`
}

/** The marker a published issue carries, which an uncertain publication is
 *  reconciled by. */
export function draftMarker(issue: Pick<OperatorIssue, 'id'>): string {
  return `<!-- tracon-issue-draft:${issue.id} -->`
}

/** The row's meta: where it publishes, how long its body is, how many
 *  attachments it carries. */
export function draftSummary(issue: Pick<OperatorIssue, 'body' | 'attachments_json'>): string[] {
  const lines = issue.body.split('\n').length
  const count = attachments(issue).length
  const parts = [`→ ${ISSUE_REPO}`, `${lines} line${lines === 1 ? '' : 's'}`]
  if (count) parts.push(`${count} attachment${count === 1 ? '' : 's'}`)
  return parts
}

/** The draft's own page. */
export function draftHref(issue: Pick<OperatorIssue, 'id'>): string {
  return `/issue-drafts/${encodeURIComponent(issue.id)}`
}
