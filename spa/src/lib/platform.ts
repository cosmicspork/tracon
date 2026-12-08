// Which desktop the interface runs on, for the few styles that must differ by
// platform rather than by pointer or width.

/** The parts of `navigator` read here, so a test can pass its own. */
export interface PlatformHints {
  platform?: string
  userAgent?: string
  userAgentData?: { platform?: string }
}

/** Whether this is macOS: the desktop app's WKWebView or a Mac browser.
 *  `userAgentData` first (Chromium), then `platform` ("MacIntel" also for
 *  Apple silicon), then the user agent string. An iPad that reports itself
 *  as a Mac has a coarse pointer, which the CSS rule still requires. */
export function isMac(hints: PlatformHints): boolean {
  const named = hints.userAgentData?.platform || hints.platform || ''
  if (named) return /^mac/i.test(named)
  return /Macintosh|Mac OS X/.test(hints.userAgent ?? '') && !/iPhone|iPad|iPod/.test(hints.userAgent ?? '')
}

/** Marks `<html>` with `mac` on macOS. Called before the app mounts, so the
 *  rule keyed on it holds from the first paint of any content. */
export function markPlatform(root: { classList: { toggle(name: string, on: boolean): void } }, hints: PlatformHints): void {
  root.classList.toggle('mac', isMac(hints))
}
