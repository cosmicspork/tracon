// Which side of a phone's screen the navigation mark sits on: a per-device
// choice (Settings › This device › Navigation, "Mark side"), kept in localStorage
// like the colour scheme. Right unless the operator chose left.

import type { Side } from '@tracon/ui/bloom'

export const MARK_SIDE_KEY = 'tracon-mark-side'

export function parseSide(raw: string | null | undefined): Side {
  return raw === 'left' ? 'left' : 'right'
}

class MarkSide {
  side = $state<Side>(read())
  #listeners = new Set<() => void>()

  /** Calls `fn` after each change of side; returns a function that stops it. */
  onChange(fn: () => void): () => void {
    this.#listeners.add(fn)
    return () => void this.#listeners.delete(fn)
  }

  set(side: Side) {
    const changed = side !== this.side
    this.side = side
    if (changed) for (const fn of this.#listeners) fn()
    try {
      if (side === 'right') localStorage.removeItem(MARK_SIDE_KEY)
      else localStorage.setItem(MARK_SIDE_KEY, side)
    } catch {
      /* blocked storage: the choice lasts for this page */
    }
  }
}

function read(): Side {
  try {
    return parseSide(typeof localStorage === 'undefined' ? null : localStorage.getItem(MARK_SIDE_KEY))
  } catch {
    return 'right'
  }
}

export const markSide = new MarkSide()
