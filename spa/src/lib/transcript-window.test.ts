import { expect, test } from 'bun:test'

import { groupLog } from './log'
import { timeline, type Item } from './timeline'
import { hiddenAtOpen, revealEarlier, turnCount, turnWindow, TURN_WINDOW } from './transcript-window'
import type { Event } from './types'

const T0 = 1_790_000_000_000

/// A session of `turns` finished turns: a boot record, then for each turn a
/// prompt, one call with its result, a message and the turn's end.
function session(turns: number): Item[] {
  let seq = 0
  const ev = (kind: string, payload: Record<string, unknown>, at: number, ref: string | null = null): Event => {
    seq += 1
    return { seq, node_id: 'n', session_id: 's', kind, ref_id: ref, payload, at_ms: T0 + at, mono_ms: seq }
  }
  const events: Event[] = [ev('session_started', { model: 'sonnet' }, 0)]
  for (let t = 1; t <= turns; t++) {
    const at = t * 10_000
    events.push(
      ev('user_prompt', { text: `prompt ${t}` }, at),
      ev('tool_call', { title: 'Read', kind: 'read', raw_input: { file_path: `/w/f${t}.rs` } }, at + 1000, `c${t}`),
      ev('tool_result', { status: 'completed', output: 'ok' }, at + 1500, `c${t}`),
      ev('message', { text: `answer ${t}` }, at + 2000),
      ev('turn_end', { usage: { total_tokens: 100 } }, at + 3000),
    )
  }
  return timeline(groupLog(events, new Map(), new Map()), events)
}

const turnsOf = (items: Item[]) => items.flatMap((i) => (i.type === 'turn' ? [i.n] : []))

test('a session opens on its last twenty turns', () => {
  expect(TURN_WINDOW).toBe(20)
  expect(hiddenAtOpen(0)).toBe(0)
  expect(hiddenAtOpen(20)).toBe(0)
  expect(hiddenAtOpen(21)).toBe(1)
  expect(hiddenAtOpen(45)).toBe(25)
})

test('a short session is drawn whole, boot block and all', () => {
  const items = session(3)
  const w = turnWindow(items, hiddenAtOpen(turnCount(items)))
  expect(w.hidden).toBe(0)
  expect(w.offset).toBe(0)
  expect(w.items).toBe(items)
  expect(w.items[0].type).toBe('boot')
})

test('the cut is at a turn header, and every row of a shown turn is kept', () => {
  const items = session(25)
  expect(turnCount(items)).toBe(25)
  const w = turnWindow(items, hiddenAtOpen(25))
  expect(w.hidden).toBe(5)
  expect(w.items[0]).toMatchObject({ type: 'turn', n: 6 })
  expect(turnsOf(w.items)).toEqual(Array.from({ length: 20 }, (_, i) => i + 6))
  expect(items.slice(0, w.offset).some((i) => i.type === 'boot')).toBe(true)
  // Nothing of turn 6 or later is left behind the cut, and nothing earlier is shown.
  expect(w.items).toEqual(items.slice(w.offset))
  expect(items.slice(0, w.offset).every((i) => !('turn' in i) || i.turn < 6)).toBe(true)
  expect(w.items.every((i) => !('turn' in i) || i.turn >= 6)).toBe(true)
})

test('each step shows twenty more turns until none are hidden', () => {
  let hidden = hiddenAtOpen(45)
  expect(hidden).toBe(25)
  let step = revealEarlier(hidden)
  expect(step).toEqual({ hidden: 5, revealed: 20 })
  hidden = step.hidden
  step = revealEarlier(hidden)
  expect(step).toEqual({ hidden: 0, revealed: 5 })
  expect(revealEarlier(0)).toEqual({ hidden: 0, revealed: 0 })
  const items = session(45)
  expect(turnWindow(items, 5).items[0]).toMatchObject({ type: 'turn', n: 6 })
  expect(turnWindow(items, 0).items).toBe(items)
})

test('a turn that arrives later joins the tail and hides nothing more', () => {
  const hidden = hiddenAtOpen(25)
  const before = turnWindow(session(25), hidden)
  const after = turnWindow(session(27), hidden)
  expect(after.hidden).toBe(before.hidden)
  expect(turnsOf(after.items)).toEqual([...turnsOf(before.items), 26, 27])
})

test('the last turn is never hidden, and a session with no turns has nothing to hide', () => {
  const items = session(3)
  const w = turnWindow(items, 99)
  expect(w.hidden).toBe(2)
  expect(turnsOf(w.items)).toEqual([3])
  const boot = session(0)
  expect(turnWindow(boot, 5)).toEqual({ items: boot, offset: 0, hidden: 0 })
})
