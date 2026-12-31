// How much of a long transcript is drawn. A session opens on its latest
// turns; the earlier ones stay out of the page until asked for. The count of
// hidden turns is what is kept, so turns that arrive later join the tail and
// hide nothing more.

import type { Item } from './timeline'

/** Turns a session opens with, and how many each "show earlier" adds. */
export const TURN_WINDOW = 20

export function turnCount(items: Item[]): number {
  let n = 0
  for (const item of items) if (item.type === 'turn') n += 1
  return n
}

/** How many of a session's `turns` are hidden when it is opened. */
export function hiddenAtOpen(turns: number, size = TURN_WINDOW): number {
  return Math.max(0, turns - size)
}

/** The hidden count after one "show earlier", and how many turns that shows. */
export function revealEarlier(hidden: number, size = TURN_WINDOW): { hidden: number; revealed: number } {
  const revealed = Math.max(0, Math.min(hidden, size))
  return { hidden: Math.max(0, hidden - revealed), revealed }
}

export interface TurnWindow {
  /** The rows to draw: from the first shown turn's header to the end. */
  items: Item[]
  /** Where `items` starts in the whole list, so a row keeps its key. */
  offset: number
  /** Turns left out, never more than there are turns to leave out. */
  hidden: number
}

/// `items` without its first `hidden` turns, and without whatever came
/// before them: the boot block and any row ahead of the first prompt. The cut
/// is always at a turn's header, so a turn is never separated from its calls.
/// The last turn is never hidden.
export function turnWindow(items: Item[], hidden: number): TurnWindow {
  const most = Math.max(0, turnCount(items) - 1)
  const skip = Math.max(0, Math.min(Math.floor(hidden), most))
  if (skip === 0) return { items, offset: 0, hidden: 0 }
  let seen = 0
  const offset = items.findIndex((item) => item.type === 'turn' && seen++ === skip)
  return { items: items.slice(offset), offset, hidden: skip }
}
