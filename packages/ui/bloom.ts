// The bloom: a phone's navigation as one round mark in the thumb corner that
// fans its destinations out on a 90° arc. These are its pure parts, the plan,
// the geometry and the hit test; `svelte/Bloom.svelte` draws them.
//
// Angles are measured from straight up (0) toward the screen's centre (π/2).
// `dir` is 1 for a mark on the right-hand side and -1 for one on the left;
// x and y are screen offsets from the mark's centre (y grows downward).

/** How many of the navigation's entries are petals; the rest are under More. */
export const BLOOM_PETALS = 6

/** The mark's size and where it sits, in px from the side and the bottom edge. */
export const MARK = { size: 56, offsetSide: 22, offsetBottom: 26 } as const

/** Within this distance of the mark's centre a release selects nothing. */
export const CANCEL_RADIUS = 64

/** Beyond this distance a pointer is heading nowhere in particular. */
export const REACH = 400

/** A press shorter than this that never left the cancel circle is a tap. */
export const TAP_MS = 300

export type Side = 'left' | 'right'

/** One petal: where it goes, and how it is marked. */
export type BloomItem = {
  key: string
  label: string
  href: string
  /** The screen being shown is this one: an accent border. */
  current?: boolean
  /** Something here waits on the operator: an amber dot. */
  dot?: boolean
  /** The last petal, for everything else: dashed. */
  more?: boolean
}

export function dirOf(side: Side): 1 | -1 {
  return side === 'left' ? -1 : 1
}

/**
 * The petals: the first `BLOOM_PETALS` of `shown` (the entries the operator
 * has not hidden, in their order), then `more`. Fewer entries make fewer
 * petals; More is always last.
 */
export function petalPlan<T>(shown: readonly T[], more: T): T[] {
  return [...shown.slice(0, BLOOM_PETALS), more]
}

/** The arc's radius for a viewport this wide: viewport − 160, between 170 and 230. */
export function bloomRadius(viewportWidth: number): number {
  return Math.max(170, Math.min(230, viewportWidth - 160))
}

/** The angle between neighbouring petals, for `n` of them on the 90° arc. */
export function petalStep(n: number): number {
  return n > 1 ? Math.PI / 2 / (n - 1) : 0
}

export type Point = { x: number; y: number }

/** Where petal `i` of `n` sits, and where its label sits, from the mark's centre. */
export function petalPosition(i: number, n: number, radius: number, side: Side): { petal: Point; label: Point; angle: number } {
  const dir = dirOf(side)
  const t = i * petalStep(n)
  const lr = radius + 38 + 24 * Math.sin(t)
  return {
    angle: t,
    petal: { x: -dir * radius * Math.sin(t), y: -radius * Math.cos(t) },
    label: { x: -dir * lr * Math.sin(t), y: -lr * Math.cos(t) },
  }
}

/**
 * Which petal a held pointer at (dx, dy) from the mark's centre is heading
 * for, by direction rather than by landing on it, or -1 for none: inside the
 * cancel circle, too far away, or outside the arc.
 */
export function bloomHit(dx: number, dy: number, n: number, side: Side): number {
  if (n < 1) return -1
  const dir = dirOf(side)
  const step = petalStep(n)
  const d = Math.hypot(dx, dy)
  const t = Math.atan2(-dir * dx, -dy)
  if (n === 1) return d >= CANCEL_RADIUS && d < REACH && Math.abs(t) < Math.PI / 4 ? 0 : -1
  const inArc = t > -step / 2 && t < Math.PI / 2 + step / 2
  return d >= CANCEL_RADIUS && d < REACH && inArc ? Math.round(t / step) : -1
}

/** The mark's hand, in degrees clockwise from straight up: at rest 45°, else at the selected petal. */
export function handAngle(selected: number, n: number, side: Side): number {
  if (selected < 0) return 45
  return (-dirOf(side) * selected * petalStep(n) * 180) / Math.PI
}

export type Release = 'navigate' | 'open' | 'close'

/**
 * What letting go of the mark does. On a selected petal: go there. A press
 * under `TAP_MS` that never left the cancel circle is a tap, which leaves a
 * fan that was closed open (tap mode) and closes one that was open. Anything
 * else closes it with nothing done.
 */
export function bloomRelease(r: { selected: number; pressMs: number; leftCircle: boolean; wasOpen: boolean; cancelled?: boolean }): Release {
  if (r.cancelled) return 'close'
  if (r.selected >= 0) return 'navigate'
  const tap = !r.leftCircle && r.pressMs < TAP_MS
  return tap && !r.wasOpen ? 'open' : 'close'
}
