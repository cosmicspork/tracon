import { describe, expect, test } from 'bun:test'
import { nestUnder, sharedUse, startedUnder } from './coordinator'
import type { Session, SessionStarter } from './types'

const s = (o: Partial<Session>) => ({ tokens_used: 0, open_turn_tokens: 0, budget_tokens: 0, state: 'running', ...o }) as Session

describe('coordinator', () => {
  test('a running session holds its budget, an ended one what it spent', () => {
    expect(sharedUse([s({ tokens_used: 100, budget_tokens: 600 }), s({ tokens_used: 300, budget_tokens: 900, state: 'closed' })])).toEqual({
      spent: 400,
      held: 900,
    })
  })

  test("a coordinator's sessions are listed under it, and others keep their place", () => {
    const starters = [
      { session_id: 'b', caller: 'session:c' },
      { session_id: 'x', caller: 'external' },
      { session_id: 'y', caller: 'session:gone' },
    ] as SessionStarter[]
    const parentOf = startedUnder(starters, new Set(['c']))
    expect([...parentOf]).toEqual([['b', 'c']])
    const rows = [{ id: 'b' }, { id: 'x' }, { id: 'c' }, { id: 'y' }]
    expect(nestUnder(rows, parentOf).map((r) => `${r.depth}${r.row.id}`)).toEqual(['0x', '0c', '1b', '0y'])
    // Its coordinator not listed: the session stays at the top level.
    expect(nestUnder([{ id: 'b' }], parentOf).map((r) => r.depth)).toEqual([0])
  })
})
