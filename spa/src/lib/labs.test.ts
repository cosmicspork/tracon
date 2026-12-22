import { describe, expect, it } from 'bun:test'
import { flagOn, type Labs } from './labs'

const LABS: Labs = {
  flags: [
    { id: 'on-one', title: 'On', description: 'On.', added_in: '0.80.0', on: true },
    { id: 'off-one', title: 'Off', description: 'Off.', added_in: '0.80.0', on: false },
  ],
  scope: 'mesh',
  writable: true,
  refused: null,
}

describe('flagOn', () => {
  it('is on only for a listed flag that is on', () => {
    expect(flagOn(LABS, 'on-one')).toBe(true)
    expect(flagOn(LABS, 'off-one')).toBe(false)
    expect(flagOn(LABS, 'unlisted')).toBe(false)
  })
  it('is off before the node answers', () => {
    expect(flagOn(null, 'on-one')).toBe(false)
  })
})
