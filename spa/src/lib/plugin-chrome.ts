// The chrome bridge into a plugin's frame. On a phone the navigation mark
// floats in a bottom corner, and a plugin page ends above a strip that holds
// it. The interface tells the page where the mark is: once in the frame's URL
// (`tracon_mark`) and then by message, on load, when the mark changes side and
// when the viewport crosses the phone breakpoint. A page that answers
// `tracon/chrome-ready` keeps the corner clear itself, so it gets the full
// height. The plugin side is connectChrome in @tracon/ui.

import {
  CHROME_MESSAGE,
  CHROME_READY,
  MARK_INSET,
  MARK_PARAM,
  type ChromeMessage,
} from '@tracon/ui'
import { MARK, type Side } from '@tracon/ui/bloom'

/** The phone breakpoint, as surface.svelte.ts and the stylesheets use it. */
export const PHONE_QUERY = '(max-width: 700px)'

/** What the interface tells a frame: the mark on a phone, nothing at desktop width. */
export function chromeMessage(phone: boolean, side: Side, safeBottom: number): ChromeMessage {
  if (!phone) return { type: CHROME_MESSAGE, insetBottom: 0, mark: null }
  return {
    type: CHROME_MESSAGE,
    insetBottom: MARK_INSET + Math.max(0, Math.round(safeBottom)),
    mark: { side, size: MARK.size, offsetSide: MARK.offsetSide, offsetBottom: MARK.offsetBottom },
  }
}

/** `url` with `tracon_mark=<mark>` in its query, replacing one already there. */
export function markedFrameUrl(url: string, mark: Side | 'none'): string {
  try {
    const u = new URL(url)
    u.searchParams.set(MARK_PARAM, mark)
    return u.toString()
  } catch {
    return url
  }
}

type MediaLike = Pick<MediaQueryList, 'matches' | 'addEventListener' | 'removeEventListener'>
type Target = Pick<Window, 'addEventListener' | 'removeEventListener'>

export type ChromeEnv = {
  side: () => Side
  /** The phone breakpoint, or null where there is no matchMedia. */
  phone: MediaLike | null
  /** Calls its argument when the mark changes side. */
  subscribe: (fn: () => void) => () => void
  /** The shell's bottom safe-area inset, in px. */
  safeBottom: () => number
  /** Where the frame's answer arrives: this window. */
  target: Target
}

/** env(safe-area-inset-bottom) in px, read from a probe element. */
function measureSafeBottom(): number {
  if (typeof document === 'undefined') return 0
  const probe = document.createElement('div')
  probe.style.cssText =
    'position:fixed;bottom:0;left:0;width:0;height:env(safe-area-inset-bottom,0px);visibility:hidden;pointer-events:none'
  document.body.appendChild(probe)
  const h = probe.getBoundingClientRect().height
  probe.remove()
  return h
}

/** This window's env, around the mark side's state (markSide.svelte.ts). */
export function browserChromeEnv(side: () => Side, subscribe: (fn: () => void) => () => void): ChromeEnv {
  return {
    side,
    phone: typeof matchMedia === 'function' ? matchMedia(PHONE_QUERY) : null,
    subscribe,
    safeBottom: measureSafeBottom,
    target: window,
  }
}

/** The mark as the frame's first paint should see it. */
export function currentMark(side: Side, phone: boolean): Side | 'none' {
  return phone ? side : 'none'
}

type FrameLike = Pick<HTMLIFrameElement, 'addEventListener' | 'removeEventListener'> & {
  readonly contentWindow: Pick<Window, 'postMessage'> | null
}

/** The origin a plugin page has: opaque, which a browser names `null`. */
export const PAGE_ORIGIN = 'null'

/**
 * Posts the chrome to `frame`: on the frame's load, when the mark changes
 * side, and when the viewport crosses the phone breakpoint. The page's origin
 * is opaque, which no target origin names, so the message goes to `*`; it says
 * only where the mark is. `ready(true)` when the frame's own window, from an
 * opaque origin, answers `tracon/chrome-ready`; `ready(false)` on each load,
 * so a new page in the frame keeps the strip until it answers too. Returns a
 * function that stops it.
 */
export function bridgeFrameChrome(frame: FrameLike, ready: (answered: boolean) => void, env: ChromeEnv): () => void {
  const post = () => {
    const message = chromeMessage(env.phone?.matches ?? false, env.side(), env.safeBottom())
    frame.contentWindow?.postMessage(message, '*')
  }
  const onLoad = () => {
    ready(false)
    post()
  }
  const onMessage = (event: MessageEvent) => {
    if (!frame.contentWindow || event.source !== frame.contentWindow || event.origin !== PAGE_ORIGIN) return
    const data = event.data as { type?: unknown } | null
    if (data && typeof data === 'object' && data.type === CHROME_READY) ready(true)
  }
  frame.addEventListener('load', onLoad)
  env.phone?.addEventListener('change', post)
  env.target.addEventListener('message', onMessage as EventListener)
  const unsubscribe = env.subscribe(post)
  return () => {
    frame.removeEventListener('load', onLoad)
    env.phone?.removeEventListener('change', post)
    env.target.removeEventListener('message', onMessage as EventListener)
    unsubscribe()
  }
}
