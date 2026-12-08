import { describe, expect, test } from 'bun:test'
import { isMac, markPlatform } from './platform'

const MAC_SAFARI = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15'
const LINUX_WEBKITGTK = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)'
const WINDOWS_EDGE = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36 Edg/142.0.0.0'
const IPHONE = 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148'

describe('isMac', () => {
  test('is true for macOS, by userAgentData, platform or user agent', () => {
    expect(isMac({ userAgentData: { platform: 'macOS' } })).toBe(true)
    expect(isMac({ platform: 'MacIntel', userAgent: MAC_SAFARI })).toBe(true)
    expect(isMac({ userAgent: MAC_SAFARI })).toBe(true)
  })
  test('is false on Linux (WebKitGTK), Windows and phones', () => {
    expect(isMac({ platform: 'Linux x86_64', userAgent: LINUX_WEBKITGTK })).toBe(false)
    expect(isMac({ userAgentData: { platform: 'Linux' }, platform: 'Linux x86_64' })).toBe(false)
    expect(isMac({ userAgentData: { platform: 'Windows' }, platform: 'Win32', userAgent: WINDOWS_EDGE })).toBe(false)
    expect(isMac({ userAgent: LINUX_WEBKITGTK })).toBe(false)
    expect(isMac({ platform: 'iPhone', userAgent: IPHONE })).toBe(false)
    expect(isMac({ userAgent: IPHONE })).toBe(false)
  })
})

describe('markPlatform', () => {
  const root = () => {
    const names = new Set<string>()
    return { names, classList: { toggle: (name: string, on: boolean) => void (on ? names.add(name) : names.delete(name)) } }
  }
  test('marks <html> mac only on macOS', () => {
    const mac = root()
    markPlatform(mac, { platform: 'MacIntel' })
    expect([...mac.names]).toEqual(['mac'])
    const linux = root()
    markPlatform(linux, { platform: 'Linux x86_64', userAgent: LINUX_WEBKITGTK })
    expect([...linux.names]).toEqual([])
  })
})

describe('the overscroll rule', () => {
  test('applies only under html.mac, never to every desktop', async () => {
    const css = await Bun.file(new URL('../app.css', import.meta.url)).text()
    const rules = [...css.matchAll(/([^{}]+)\{[^{}]*overscroll-behavior:\s*none/g)].map((m) => m[1].trim())
    expect(rules.length).toBeGreaterThan(0)
    for (const selector of rules) expect(selector).toMatch(/^html\.mac\b/)
  })
})
