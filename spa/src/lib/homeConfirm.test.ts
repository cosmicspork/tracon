import { describe, expect, test } from 'bun:test'

import { HOME_CONFIRM_KIND, homeConfirmFromHash, homeOrigin, proofFromMessage } from './homeConfirm'

const T = 'b'.repeat(64)
const OP = 'c'.repeat(64)

describe('confirming at home', () => {
  test('home reads only a well formed ask from its address', () => {
    const ask = homeConfirmFromHash(`#home-confirm=1&target=${T}&op=${OP}&action=POST+%2Fapi%2Fx&summary=Do+it`)
    expect(ask).toEqual({ target: T, op_hash: OP, action: 'POST /api/x', summary: 'Do it' })
    // Asked from another node's window: home hands the proof back there.
    const V = 'd'.repeat(64)
    expect(homeConfirmFromHash(`#home-confirm=1&target=${T}&op=${OP}&via=${V}`)).toEqual({ target: T, op_hash: OP, via: V })
    expect(homeConfirmFromHash(`#home-confirm=1&target=${T}&op=${OP}&via=${T}`)).toEqual({ target: T, op_hash: OP })
    expect(homeConfirmFromHash(`#home-confirm=1&target=${T}&op=${OP}&via=nope`)).toBeNull()
    // A device approval's answer: home confirms it with its own passkey only.
    expect(homeConfirmFromHash(`#home-confirm=1&target=${T}&op=${OP}&own=1`)).toEqual({ target: T, op_hash: OP, own: true })
    for (const hash of ['', `#target=${T}&op=${OP}`, `#home-confirm=1&target=short&op=${OP}`, `#home-confirm=1&target=${T}`]) {
      expect(homeConfirmFromHash(hash)).toBeNull()
    }
  })

  test('a node trusts only an https home (or localhost)', () => {
    expect(homeOrigin('https://home.example.org/#home-confirm=1')).toBe('https://home.example.org')
    expect(homeOrigin('http://localhost:8080/#x')).toBe('http://localhost:8080')
    expect(homeOrigin('http://home.example.org/')).toBeNull()
    expect(homeOrigin('javascript:alert(1)')).toBeNull()
  })

  test("the node's window takes a proof only from home, for its own request", () => {
    const home = 'https://home.example.org'
    const data = { kind: HOME_CONFIRM_KIND, op_hash: OP, proof: 'home.abc' }
    expect(proofFromMessage({ origin: home, data }, home, OP)).toBe('home.abc')
    expect(proofFromMessage({ origin: 'https://evil.example', data }, home, OP)).toBeNull()
    expect(proofFromMessage({ origin: home, data }, home, 'd'.repeat(64))).toBeNull()
    expect(proofFromMessage({ origin: home, data: { ...data, proof: 'x' } }, home, OP)).toBeNull()
    expect(proofFromMessage({ origin: home, data: 'nope' }, home, OP)).toBeNull()
  })
})
