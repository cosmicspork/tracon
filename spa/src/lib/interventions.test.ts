import { expect, test } from 'bun:test'

import { withPeers } from './interventions'

test("a peer's items join this node's, once each, marked with the peer", () => {
  const own = [{ id: 'q1' }, { id: 'q2' }]
  const peers = new Map([
    ['peer-a', [{ id: 'q2' }, { id: 'q3' }]],
    ['peer-b', [{ id: 'q3' }, { id: 'q4' }]],
  ])
  expect(withPeers(own, peers)).toEqual([
    { id: 'q1' },
    { id: 'q2' },
    { id: 'q3', held_by: 'peer-a' },
    { id: 'q4', held_by: 'peer-b' },
  ])
  expect(withPeers(own, new Map())).toEqual(own)
})
