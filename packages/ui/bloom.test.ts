import { describe, expect, test } from 'bun:test'
import { bloomHit, bloomRadius, bloomRelease, handAngle, petalPlan, petalPosition, petalStep } from './bloom'

describe('the petal plan', () => {
  test('six shown entries, then More', () => {
    expect(petalPlan(['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'], 'more')).toEqual(['a', 'b', 'c', 'd', 'e', 'f', 'more'])
  })
  test('fewer than six make fewer petals, More still last', () => {
    expect(petalPlan(['a', 'b', 'c'], 'more')).toEqual(['a', 'b', 'c', 'more'])
    expect(petalPlan([], 'more')).toEqual(['more'])
  })
})

describe('the geometry', () => {
  test('the radius follows the viewport, between 170 and 230', () => {
    expect(bloomRadius(320)).toBe(170)
    expect(bloomRadius(390)).toBe(230)
    expect(bloomRadius(360)).toBe(200)
    expect(bloomRadius(700)).toBe(230)
  })

  test.each([320, 390, 700])('at %ipx the first petal is straight up and the last toward the centre', (w) => {
    const r = bloomRadius(w)
    const first = petalPosition(0, 7, r, 'right')
    expect(first.petal.x).toBeCloseTo(0)
    expect(first.petal.y).toBeCloseTo(-r)
    const last = petalPosition(6, 7, r, 'right')
    expect(last.petal.x).toBeCloseTo(-r)
    expect(last.petal.y).toBeCloseTo(0)
    // Labels sit outside the arc, further out toward the centre.
    expect(first.label.y).toBeCloseTo(-(r + 38))
    expect(last.label.x).toBeCloseTo(-(r + 38 + 24))
    // Every petal stays inside the viewport for a mark 50px from the right edge.
    for (let i = 0; i < 7; i++) expect(50 + petalPosition(i, 7, r, 'right').petal.x).toBeGreaterThan(-w + 24)
  })

  test('a left-hand mark mirrors the arc', () => {
    const right = petalPosition(3, 7, 200, 'right')
    const left = petalPosition(3, 7, 200, 'left')
    expect(left.petal.x).toBeCloseTo(-right.petal.x)
    expect(left.petal.y).toBeCloseTo(right.petal.y)
    expect(left.label.x).toBeCloseTo(-right.label.x)
  })
})

describe('the hit test', () => {
  const n = 7
  const at = (i: number, d: number, side: 'left' | 'right' = 'right') => {
    const t = i * petalStep(n)
    const dir = side === 'left' ? -1 : 1
    return [-dir * d * Math.sin(t), -d * Math.cos(t)] as const
  }

  test('each petal is selected by heading toward it, near or far', () => {
    for (let i = 0; i < n; i++) {
      expect(bloomHit(...at(i, 100), n, 'right')).toBe(i)
      expect(bloomHit(...at(i, 300), n, 'right')).toBe(i)
      expect(bloomHit(...at(i, 100, 'left'), n, 'left')).toBe(i)
    }
  })

  test('the cancel circle and beyond reach select nothing', () => {
    expect(bloomHit(0, -63, n, 'right')).toBe(-1)
    expect(bloomHit(...at(2, 30), n, 'right')).toBe(-1)
    expect(bloomHit(...at(2, 400), n, 'right')).toBe(-1)
  })

  test('outside the arc selects nothing, on either side', () => {
    // Straight down, and away from the centre.
    expect(bloomHit(0, 120, n, 'right')).toBe(-1)
    expect(bloomHit(120, 0, n, 'right')).toBe(-1)
    expect(bloomHit(-120, 0, n, 'left')).toBe(-1)
    // Toward the centre is the last petal for a right-hand mark and outside for a left one.
    expect(bloomHit(-120, 0, n, 'right')).toBe(n - 1)
    expect(bloomHit(-120, -1, n, 'left')).toBe(-1)
    // Just past half a step beyond either end of the arc.
    const half = petalStep(n) / 2 + 0.01
    expect(bloomHit(-Math.sin(-half) * 150, -Math.cos(-half) * 150, n, 'right')).toBe(-1)
  })

  test('the hand rests at 45° and points at the selected petal', () => {
    expect(handAngle(-1, n, 'right')).toBe(45)
    expect(handAngle(0, n, 'right')).toBeCloseTo(0)
    expect(handAngle(n - 1, n, 'right')).toBeCloseTo(-90)
    expect(handAngle(n - 1, n, 'left')).toBeCloseTo(90)
  })
})

describe('letting go', () => {
  test('on a selected petal it navigates', () => {
    expect(bloomRelease({ selected: 2, pressMs: 900, leftCircle: true, wasOpen: false })).toBe('navigate')
  })
  test('a quick tap that stayed on the mark opens tap mode, or closes a fan already open', () => {
    expect(bloomRelease({ selected: -1, pressMs: 120, leftCircle: false, wasOpen: false })).toBe('open')
    expect(bloomRelease({ selected: -1, pressMs: 120, leftCircle: false, wasOpen: true })).toBe('close')
  })
  test('a long press, or one that left and came back, closes with nothing done', () => {
    expect(bloomRelease({ selected: -1, pressMs: 300, leftCircle: false, wasOpen: false })).toBe('close')
    expect(bloomRelease({ selected: -1, pressMs: 120, leftCircle: true, wasOpen: false })).toBe('close')
  })
  test('a cancelled pointer closes', () => {
    expect(bloomRelease({ selected: 3, pressMs: 100, leftCircle: true, wasOpen: false, cancelled: true })).toBe('close')
  })
})
