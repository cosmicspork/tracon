import { invoke } from '@tauri-apps/api/core'
import { desktopUpdatesAvailable } from './desktop-update'

// The waiting count, carried outside the page: the nav shows it only to
// someone already looking at the interface.
//
// One number, the nav badge's (`attention().count`), goes to every surface
// that can hold it:
//
// - a browser tab: "(3) " before the title, and the favicon marked;
// - an installed web app: the app icon's badge (`navigator.setAppBadge`), on
//   iOS 16.4 and later once notifications are allowed, and on desktop
//   Chrome and Edge. Android ignores it and dots the icon from the open
//   notifications instead;
// - the desktop app: handed to the app, which puts it on the Dock, beside
//   the tray icon and on the KDE or Unity taskbar entry. Its window is not a
//   tab, so the title and favicon are left alone there.

/** Past this the favicon says "9+": a 16px icon has room for two glyphs. */
const MAX_SHOWN = 9

/** The title with the count in front, or without one when nothing waits.
 *  Strips a count already there, so applying it twice changes nothing. */
export function countedTitle(title: string, count: number): string {
  const bare = title.replace(/^\(\d+\+?\) /, '')
  return count > 0 ? `(${count}) ${bare}` : bare
}

/** What the favicon's mark says. */
export function faviconLabel(count: number): string {
  return count > MAX_SHOWN ? `${MAX_SHOWN}+` : String(count)
}

let current = 0
let titleWatch: MutationObserver | null = null
let plainIcon: string | null = null
let drawn: { count: number; href: string } | null = null

/** Show `count` wherever this page can. Safe to call on every change. */
export function showWaiting(count: number): void {
  current = Math.max(0, Math.floor(count))
  if (desktopUpdatesAvailable()) {
    // The app keeps the last count it was given; a failure here only means
    // the tray falls back to its own reading of the queue.
    invoke('desktop_set_waiting', { count: current }).catch(() => {})
    return
  }
  applyTitle()
  watchTitle()
  void markFavicon(current)
  appBadge(current)
}

function applyTitle(): void {
  const want = countedTitle(document.title, current)
  if (document.title !== want) document.title = want
}

// Other screens set the title too (a plugin's page names itself, and puts the
// old one back on the way out). Rather than have each of them know about the
// count, the count follows the title wherever it goes.
function watchTitle(): void {
  if (titleWatch || typeof MutationObserver === 'undefined') return
  const el = document.querySelector('title')
  if (!el) return
  titleWatch = new MutationObserver(applyTitle)
  titleWatch.observe(el, { childList: true, characterData: true, subtree: true })
}

function appBadge(count: number): void {
  const nav = navigator as Navigator & {
    setAppBadge?: (n?: number) => Promise<void>
    clearAppBadge?: () => Promise<void>
  }
  // Rejected where the badge is not allowed (iOS before notifications are on);
  // nothing to do about that here.
  if (count > 0) nav.setAppBadge?.(count).catch(() => {})
  else nav.clearAppBadge?.().catch(() => {})
}

async function markFavicon(count: number): Promise<void> {
  const link = document.querySelector<HTMLLinkElement>('link[rel="icon"]')
  if (!link) return
  plainIcon ??= link.href
  if (count === 0) {
    link.href = plainIcon
    return
  }
  if (drawn?.count === count) {
    link.href = drawn.href
    return
  }
  const href = await drawFavicon(plainIcon, faviconLabel(count))
  // A later count may have landed while the icon loaded.
  if (href && count === current) {
    drawn = { count, href }
    link.href = href
  }
}

async function drawFavicon(src: string, label: string): Promise<string | null> {
  const size = 64
  const canvas = document.createElement('canvas')
  canvas.width = size
  canvas.height = size
  const ctx = canvas.getContext('2d')
  if (!ctx) return null
  const image = new Image()
  image.src = src
  try {
    await image.decode()
  } catch {
    return null
  }
  ctx.drawImage(image, 0, 0, size, size)
  const style = getComputedStyle(document.documentElement)
  const wait = style.getPropertyValue('--wait').trim() || '#d9a441'
  // Large enough to read at 16px, in the corner a tab's favicon keeps clear.
  const r = label.length > 1 ? 22 : 19
  const cx = size - r
  const cy = r
  ctx.beginPath()
  ctx.arc(cx, cy, r + 3, 0, Math.PI * 2)
  ctx.globalCompositeOperation = 'destination-out'
  ctx.fill()
  ctx.globalCompositeOperation = 'source-over'
  ctx.beginPath()
  ctx.arc(cx, cy, r, 0, Math.PI * 2)
  ctx.fillStyle = wait
  ctx.fill()
  ctx.fillStyle = '#141517'
  ctx.font = `bold ${label.length > 1 ? 26 : 32}px system-ui, sans-serif`
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  ctx.fillText(label, cx, cy + 2)
  try {
    return canvas.toDataURL('image/png')
  } catch {
    return null
  }
}
