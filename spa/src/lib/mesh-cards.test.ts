import { expect, test } from 'bun:test'
import { isMeshCard, meshMemberCard } from './mesh-cards'

const card = (args: Record<string, unknown>, tool = 'mesh_unlisted_member') => ({
  raw_input: JSON.stringify({ tool, arguments: args, approval_id: 'a1' }),
})

test('an unlisted member card reads its facts, defaulting what is missing', () => {
  const m = meshMemberCard(card({ node_id: 'ab'.repeat(32), binding: 'valid', hub: { admitted_by: 'env', admitted_by_line: "the hub's start-up admit list (TRACON_HUB_ADMIT)" } }))
  expect(m?.binding).toBe('valid')
  expect(m?.held.count).toBe(0)
  expect(m?.hub.admitted_by_line).toContain('TRACON_HUB_ADMIT')
  expect(m?.removable).toBe(false)
})

test('any other card is not a mesh card, and an unknown binding reads as missing', () => {
  expect(isMeshCard(card({}, 'doc_write'))).toBe(false)
  expect(meshMemberCard(card({}, 'doc_write'))).toBeNull()
  expect(meshMemberCard({ raw_input: 'not json' })).toBeNull()
  expect(meshMemberCard(card({ binding: 'odd' }))?.binding).toBe('missing')
})
