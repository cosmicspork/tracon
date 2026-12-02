import { expect, test } from 'bun:test'
import type { Side } from '@tracon/ui/bloom'
import { bridgeFrameChrome, chromeMessage, currentMark, markedFrameUrl, type ChromeEnv } from './plugin-chrome'

const URL_ = 'http://127.0.0.1:7441/t/abc/index.html'
const ORIGIN = 'http://127.0.0.1:7441'

test('the message names the mark on a phone and nothing at desktop width', () => {
  expect(chromeMessage(true, 'right', 34)).toEqual({
    type: 'tracon/chrome',
    insetBottom: 116,
    mark: { side: 'right', size: 56, offsetSide: 22, offsetBottom: 26 },
  })
  expect(chromeMessage(true, 'left', 0).insetBottom).toBe(82)
  expect(chromeMessage(true, 'left', 0).mark?.side).toBe('left')
  expect(chromeMessage(false, 'left', 34)).toEqual({ type: 'tracon/chrome', insetBottom: 0, mark: null })
})

test("the frame's URL carries the mark beside the theme and keeps the rest", () => {
  expect(markedFrameUrl(`${URL_}?tracon_theme=dark`, 'left')).toBe(`${URL_}?tracon_theme=dark&tracon_mark=left`)
  expect(markedFrameUrl(`${URL_}?tracon_mark=left#top`, 'none')).toBe(`${URL_}?tracon_mark=none#top`)
  expect(markedFrameUrl('not a url', 'right')).toBe('not a url')
})

// A frame, a phone breakpoint, a mark side and a window that the test drives.
const rig = (phone = true, side: Side = 'right') => {
  const posts: { message: unknown; origin: string }[] = []
  const answers: boolean[] = []
  const frameListeners = new Set<() => void>()
  const mediaListeners = new Set<() => void>()
  const subscribers = new Set<() => void>()
  const windowListeners = new Set<(e: MessageEvent) => void>()
  const state = { phone, side }
  const contentWindow = { postMessage: (message: unknown, origin: string) => void posts.push({ message, origin }) }
  const frame = {
    contentWindow,
    addEventListener: (type: string, fn: () => void) => type === 'load' && frameListeners.add(fn),
    removeEventListener: (type: string, fn: () => void) => void frameListeners.delete(fn),
  } as unknown as Parameters<typeof bridgeFrameChrome>[0]
  const env: ChromeEnv = {
    side: () => state.side,
    phone: {
      get matches() {
        return state.phone
      },
      addEventListener: (_: string, fn: () => void) => void mediaListeners.add(fn),
      removeEventListener: (_: string, fn: () => void) => void mediaListeners.delete(fn),
    } as unknown as ChromeEnv['phone'],
    subscribe: (fn) => {
      subscribers.add(fn)
      return () => void subscribers.delete(fn)
    },
    safeBottom: () => 34,
    target: {
      addEventListener: (type: string, fn: unknown) => type === 'message' && windowListeners.add(fn as never),
      removeEventListener: (_: string, fn: unknown) => void windowListeners.delete(fn as never),
    } as unknown as ChromeEnv['target'],
  }
  const stop = bridgeFrameChrome(frame, URL_, (a) => answers.push(a), env)
  return {
    posts,
    answers,
    stop,
    contentWindow,
    load: () => frameListeners.forEach((fn) => fn()),
    move: (s: Side) => {
      state.side = s
      subscribers.forEach((fn) => fn())
    },
    resize: (p: boolean) => {
      state.phone = p
      mediaListeners.forEach((fn) => fn())
    },
    receive: (data: unknown, source: unknown = contentWindow, origin = ORIGIN) =>
      windowListeners.forEach((fn) => fn({ data, source, origin } as MessageEvent)),
    listening: () => frameListeners.size + mediaListeners.size + subscribers.size + windowListeners.size,
  }
}

test('it posts the chrome on load, to the frame origin and never *', () => {
  const r = rig()
  expect(r.posts).toEqual([])
  r.load()
  expect(r.posts).toEqual([{ message: chromeMessage(true, 'right', 34), origin: ORIGIN }])
})

test('it posts again when the mark changes side and when the viewport crosses the breakpoint', () => {
  const r = rig()
  r.move('left')
  r.resize(false)
  r.resize(true)
  expect(r.posts.map((p) => (p.message as { mark: { side: string } | null }).mark?.side ?? null)).toEqual([
    'left',
    null,
    'left',
  ])
  expect(r.posts.every((p) => p.origin === ORIGIN)).toBe(true)
})

test('the answer from the frame gives it the full height; each load takes it back', () => {
  const r = rig()
  r.load()
  r.receive({ type: 'tracon/chrome-ready' })
  expect(r.answers).toEqual([false, true])
  // A new page in the frame keeps the strip until it answers too.
  r.load()
  expect(r.answers).toEqual([false, true, false])
})

test('an answer from another window, another origin or of another type is ignored', () => {
  const r = rig()
  r.receive({ type: 'tracon/chrome-ready' }, {})
  r.receive({ type: 'tracon/chrome-ready' }, r.contentWindow, 'http://127.0.0.1:9999')
  r.receive({ type: 'tracon/theme' })
  r.receive('tracon/chrome-ready')
  r.receive(null)
  expect(r.answers).toEqual([])
})

test('stopping it removes every listener', () => {
  const r = rig()
  expect(r.listening()).toBe(4)
  r.stop()
  expect(r.listening()).toBe(0)
})

test('the first paint sees the mark only on a phone', () => {
  expect(currentMark('left', true)).toBe('left')
  expect(currentMark('left', false)).toBe('none')
})
