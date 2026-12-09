// The colour scheme for a page built on @tracon/ui: the interface itself, or a
// plugin page framed by it. tokens.css reads `data-theme` on the root element;
// with none, the page follows the system setting.

export type Theme = 'auto' | 'light' | 'dark'

/** The `type` of the message the interface posts to a framed plugin page. */
export const THEME_MESSAGE = 'tracon/theme'

/** The query parameter carrying the interface's theme into a framed page. */
export const THEME_PARAM = 'tracon_theme'

/** What the interface posts to a plugin frame: always resolved, never `auto`. */
export type ThemeMessage = { type: typeof THEME_MESSAGE; theme: 'light' | 'dark' }

/** Sets `data-theme` for an explicit choice, or removes it to follow the system. */
export function applyTheme(theme: Theme, root: HTMLElement = document.documentElement): void {
  if (theme === 'auto') root.removeAttribute('data-theme')
  else root.setAttribute('data-theme', theme)
}

const resolved = (value: unknown): 'light' | 'dark' | null =>
  value === 'light' || value === 'dark' ? value : null

/**
 * Follows the theme of the Tracon interface framing this page. Call it once,
 * as early as possible (top of `main.ts`): it applies the `tracon_theme` query
 * parameter at once, so the first paint is already right, then applies every
 * `{ type: "tracon/theme", theme }` message posted by the parent window.
 * Messages from anywhere else, or of another shape, are ignored.
 *
 * Opened outside a frame, with no parameter and no message, it changes
 * nothing, so the page follows the system setting. Returns a function that
 * stops listening.
 */
export function connectTheme(
  win: Window = window,
  root: HTMLElement = win.document.documentElement,
): () => void {
  let initial: 'light' | 'dark' | null = null
  try {
    initial = resolved(new URLSearchParams(win.location.search).get(THEME_PARAM))
  } catch {
    /* no readable location: wait for a message */
  }
  if (initial) applyTheme(initial, root)

  const onMessage = (event: MessageEvent) => {
    if (win.parent === win || event.source !== win.parent) return
    const data = event.data as Partial<ThemeMessage> | null
    if (!data || typeof data !== 'object' || data.type !== THEME_MESSAGE) return
    const theme = resolved(data.theme)
    if (theme) applyTheme(theme, root)
  }
  win.addEventListener('message', onMessage)
  return () => win.removeEventListener('message', onMessage)
}

// The interface's own chrome over a framed page: on a phone, the navigation
// mark floats in a bottom corner. The interface says where, so a page can
// keep that corner clear and be given the whole height of the screen.

/** The `type` of the message the interface posts about its chrome. */
export const CHROME_MESSAGE = 'tracon/chrome'

/** The `type` of a framed page's answer: it keeps the mark's corner clear. */
export const CHROME_READY = 'tracon/chrome-ready'

/** The query parameter carrying the mark's side into a framed page: `left`, `right` or `none`. */
export const MARK_PARAM = 'tracon_mark'

/** The navigation mark: its side, its size, and its offsets from that side and from the bottom, in px. */
export type ChromeMark = { side: 'left' | 'right'; size: number; offsetSide: number; offsetBottom: number }

/** What the interface posts to a plugin frame about its chrome. */
export type ChromeMessage = {
  type: typeof CHROME_MESSAGE
  /** The height in px a page should leave free at its bottom edge; 0 with no mark. */
  insetBottom: number
  mark: ChromeMark | null
}

/** A framed page's answer to the interface. */
export type ChromeReady = { type: typeof CHROME_READY }

/** The inset a page leaves free before the first message: the mark and its margin, without a safe area. */
export const MARK_INSET = 82

const side = (value: unknown): 'left' | 'right' | null => (value === 'left' || value === 'right' ? value : null)

function applyChrome(root: HTMLElement, inset: number, mark: 'left' | 'right' | null): void {
  root.style.setProperty('--tracon-inset-bottom', `${Math.max(0, inset)}px`)
  if (mark) root.setAttribute('data-tracon-mark', mark)
  else root.removeAttribute('data-tracon-mark')
}

/**
 * Follows the Tracon interface's chrome over this page. Call it once, beside
 * `connectTheme`, and only once nothing is pinned, or last in a scroll, in a
 * bottom corner of the page on either side: the interface then gives the page
 * the whole height of a phone's screen, with its navigation mark floating
 * over that corner.
 *
 * It applies the `tracon_mark` query parameter at once, then every
 * `{ type: "tracon/chrome", insetBottom, mark }` message posted by the parent
 * window, as `--tracon-inset-bottom` (a length; `.page-end` pads by it) and
 * `data-tracon-mark="left|right"` on the root element. Messages from anywhere
 * else, or of another shape, are ignored. It answers the parent with
 * `{ type: "tracon/chrome-ready" }`, at once and after each message.
 *
 * Outside a frame it sets nothing, so `var(--tracon-inset-bottom, 0px)` is
 * `0px`. Returns a function that stops listening.
 */
export function connectChrome(
  win: Window = window,
  root: HTMLElement = win.document.documentElement,
): () => void {
  if (win.parent === win) return () => {}
  let initial: string | null = null
  try {
    initial = new URLSearchParams(win.location.search).get(MARK_PARAM)
  } catch {
    /* no readable location: wait for a message */
  }
  if (initial === 'none') applyChrome(root, 0, null)
  else if (side(initial)) applyChrome(root, MARK_INSET, side(initial))

  const ready = () => {
    const answer: ChromeReady = { type: CHROME_READY }
    try {
      win.parent.postMessage(answer, '*')
    } catch {
      /* a parent that refuses: it keeps its strip */
    }
  }

  const onMessage = (event: MessageEvent) => {
    if (event.source !== win.parent) return
    const data = event.data as Partial<ChromeMessage> | null
    if (!data || typeof data !== 'object' || data.type !== CHROME_MESSAGE) return
    const inset = typeof data.insetBottom === 'number' && Number.isFinite(data.insetBottom) ? data.insetBottom : 0
    const mark = data.mark && typeof data.mark === 'object' ? side(data.mark.side) : null
    applyChrome(root, inset, mark)
    ready()
  }
  win.addEventListener('message', onMessage)
  ready()
  return () => win.removeEventListener('message', onMessage)
}

/**
 * Whether `win` is a page inside Tracon's frame: it has a parent window, or
 * Tracon's `tracon_theme` parameter is on its URL. A framed page leaves
 * navigation to the interface (no sidebar of its own beside Tracon's rail),
 * and cannot be installed or open a new tab.
 */
export function isFramed(win: Window | undefined = typeof window === 'undefined' ? undefined : window): boolean {
  if (!win) return false
  if (win.parent !== win) return true
  try {
    return new URLSearchParams(win.location.search).has(THEME_PARAM)
  } catch {
    return false
  }
}

/** Whether this page is inside Tracon's frame (`isFramed()`, read once at load). */
export const framed: boolean = isFramed()
