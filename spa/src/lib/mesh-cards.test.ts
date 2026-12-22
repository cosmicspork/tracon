import { expect, test } from 'bun:test'
import { deviceCard, isMeshCard, meshAdmitCard, meshMemberCard } from './mesh-cards'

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

test('an answered invitation card reads both fingerprints, the channels and the deadline', () => {
  const p = card({ code: '7KQ4M2XA', display_code: '7KQ4 M2XA', name: 'ci', fingerprint: 'aa bb', own_fingerprint: 'cc dd', channels: ['work'], deadline_ms: 5 }, 'mesh_admit')
  expect(isMeshCard(p)).toBe(true)
  const m = meshAdmitCard(p)
  expect(m?.fingerprint).toBe('aa bb')
  expect(m?.own_fingerprint).toBe('cc dd')
  expect(m?.channels).toEqual(['work'])
  expect(m?.deadline_ms).toBe(5)
  expect(meshAdmitCard(card({}))).toBeNull()
})

test('a sign-in card lists each waiting window, and a step-up card its one request', () => {
  const signIns = card(
    { node_id: 'n1', requests: [{ id: 'r1', agent: 'tracon-desktop', addr: '198.51.100.20', created_ms: 1, expires_ms: 2, tries_left: 3 }, 'junk'] },
    'device_sign_in',
  )
  expect(isMeshCard(signIns)).toBe(true)
  const d = deviceCard(signIns)
  expect(d?.kind).toBe('sign-in')
  expect(d?.requests).toHaveLength(1)
  expect(d?.requests[0]).toMatchObject({ id: 'r1', addr: '198.51.100.20', tries_left: 3 })
  const stepUp = deviceCard(card({ request_id: 'r2', action: 'PUT /api/config', summary: 'Change node.toml', requester_session: 'abc', tries_left: 2 }, 'device_step_up'))
  expect(stepUp?.kind).toBe('step-up')
  expect(stepUp?.requests[0].id).toBe('r2')
  expect(stepUp?.summary).toBe('Change node.toml')
  expect(deviceCard(card({}, 'mesh_admit'))).toBeNull()
})
