// `use:dock`: an element pinned to the bottom of the viewport on a phone (the
// review's verdict bar, a settings save bar) says how tall it is, as `--dock`
// on the root, so the navigation mark sits above it and a growing text box
// stops short of it. At desktop width there is no mark, and it says nothing.
// Several at once: the tallest counts. Cleared when the element goes.

/** The phone breakpoint, as surface.svelte.ts and the stylesheets use it. */
const PHONE_QUERY = '(max-width: 700px)'

const heights = new Map<Element, number>()

function write(root: HTMLElement = document.documentElement) {
  const tallest = Math.max(0, ...heights.values())
  if (tallest > 0) root.style.setProperty('--dock', `${tallest}px`)
  else root.style.removeProperty('--dock')
}

export function dock(node: HTMLElement) {
  const phone = typeof matchMedia === 'function' ? matchMedia(PHONE_QUERY) : null
  const measure = () => {
    heights.set(node, phone?.matches ? node.offsetHeight : 0)
    write()
  }
  const observer = typeof ResizeObserver === 'function' ? new ResizeObserver(measure) : null
  observer?.observe(node)
  phone?.addEventListener('change', measure)
  measure()
  return {
    destroy() {
      observer?.disconnect()
      phone?.removeEventListener('change', measure)
      heights.delete(node)
      write()
    },
  }
}
