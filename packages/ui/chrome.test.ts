import { expect, test } from 'bun:test'
import { CHROME_MESSAGE, CHROME_READY, connectChrome } from './theme'

// A root element that records the attribute and the property connectChrome sets.
const fakeRoot = () => {
  const attrs = new Map<string, string>()
  const props = new Map<string, string>()
  return {
    attrs,
    props,
    setAttribute: (k: string, v: string) => void attrs.set(k, v),
    removeAttribute: (k: string) => void attrs.delete(k),
    style: { setProperty: (k: string, v: string) => void props.set(k, v) },
  } as unknown as HTMLElement & { attrs: Map<string, string>; props: Map<string, string> }
}

// A framed window whose parent records what it is sent; `framed: false`
// makes the window its own parent, as a top-level page is.
const fakeWindow = (search = '', framed = true) => {
  const listeners = new Set<(e: MessageEvent) => void>()
  const sent: { message: unknown; origin: string }[] = []
  const parent = { postMessage: (message: unknown, origin: string) => void sent.push({ message, origin }) }
  const win = {
    location: { search },
    addEventListener: (type: string, fn: (e: MessageEvent) => void) => {
      if (type === 'message') listeners.add(fn)
    },
    removeEventListener: (type: string, fn: (e: MessageEvent) => void) => {
      if (type === 'message') listeners.delete(fn)
    },
    post(data: unknown, source: unknown = win.parent) {
      for (const fn of listeners) fn({ data, source } as MessageEvent)
    },
    listeners,
    sent,
  } as unknown as Window & {
    post: (data: unknown, source?: unknown) => void
    listeners: Set<unknown>
    sent: typeof sent
  }
  ;(win as { parent: unknown }).parent = framed ? parent : win
  return win
}

const mark = (side: string) => ({ side, size: 56, offsetSide: 22, offsetBottom: 26 })

test('connectChrome applies the tracon_mark address value before any message', () => {
  const left = fakeRoot()
  connectChrome(fakeWindow('?tracon_theme=dark&tracon_mark=left'), left)
  expect(left.attrs.get('data-tracon-mark')).toBe('left')
  expect(left.props.get('--tracon-inset-bottom')).toBe('82px')

  const none = fakeRoot()
  connectChrome(fakeWindow('?tracon_mark=none'), none)
  expect(none.attrs.has('data-tracon-mark')).toBe(false)
  expect(none.props.get('--tracon-inset-bottom')).toBe('0px')

  const absent = fakeRoot()
  connectChrome(fakeWindow('?tracon_mark=up'), absent)
  expect(absent.props.size).toBe(0)
  expect(absent.attrs.size).toBe(0)
})

test('connectChrome applies a chrome message from the parent and answers it', () => {
  const root = fakeRoot()
  const win = fakeWindow()
  connectChrome(win, root)
  expect(win.sent).toEqual([{ message: { type: CHROME_READY }, origin: '*' }])

  win.post({ type: CHROME_MESSAGE, insetBottom: 116, mark: mark('right') })
  expect(root.attrs.get('data-tracon-mark')).toBe('right')
  expect(root.props.get('--tracon-inset-bottom')).toBe('116px')
  expect(win.sent).toHaveLength(2)

  win.post({ type: CHROME_MESSAGE, insetBottom: 0, mark: null })
  expect(root.attrs.has('data-tracon-mark')).toBe(false)
  expect(root.props.get('--tracon-inset-bottom')).toBe('0px')
})

test('connectChrome ignores a message from another source or of another type', () => {
  const root = fakeRoot()
  const win = fakeWindow()
  connectChrome(win, root)
  win.post({ type: CHROME_MESSAGE, insetBottom: 82, mark: mark('left') }, {})
  win.post({ type: 'tracon/theme', theme: 'dark' })
  win.post('tracon/chrome')
  win.post(null)
  expect(root.attrs.size).toBe(0)
  expect(root.props.size).toBe(0)
  expect(win.sent).toHaveLength(1)
})

test('outside a frame connectChrome sets nothing, answers no one and listens to nothing', () => {
  const root = fakeRoot()
  const win = fakeWindow('?tracon_mark=left', false)
  const stop = connectChrome(win, root)
  expect(root.attrs.size).toBe(0)
  expect(root.props.size).toBe(0)
  expect(win.listeners.size).toBe(0)
  stop()
})

test('the returned function stops listening', () => {
  const root = fakeRoot()
  const win = fakeWindow()
  connectChrome(win, root)()
  expect(win.listeners.size).toBe(0)
})
