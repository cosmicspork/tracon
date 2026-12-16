<script lang="ts">
  // An index of the cards a Settings tab renders (#1580): their titles in
  // page order, the one in view marked, and trouble lower on the page shown
  // from the top. Built from the cards actually rendered in `container` (a
  // card is a `.card` with an id, or any element with an id and
  // `data-index-title`), so it follows the node picker and whatever each
  // node shows. A sticky column on a wide screen, a "Jump to" select on a
  // narrow one. Nothing in it is specific to one tab.
  import { onDestroy, tick, untrack } from 'svelte'
  import { router } from '../../lib/router.svelte'

  let {
    container,
    section,
    card = null,
  }: {
    /** Where the cards are. */
    container: HTMLElement
    /** The tab, for the address a jump writes: `#<section>/<card>`. */
    section: string
    /** The card the address asked for, scrolled to once it is rendered. */
    card?: string | null
  } = $props()

  interface Entry {
    id: string
    title: string
    tone: 'crit' | 'wait' | null
  }

  let entries = $state<Entry[]>([])
  let current = $state<string | null>(null)
  let arrived = $state<string | null>(null)

  const CARDS = '.card[id], [id][data-index-title]'

  /** The top-level cards in `container`, in page order. */
  function cards(): HTMLElement[] {
    return [...container.querySelectorAll<HTMLElement>(CARDS)].filter((el) => {
      const outer = el.parentElement?.closest(CARDS)
      return !outer || !container.contains(outer)
    })
  }

  /** A card's title: its own word for it, else its heading's first text. */
  function titleOf(el: HTMLElement): string {
    if (el.dataset.indexTitle) return el.dataset.indexTitle
    const heading = el.querySelector('h2, h3')
    const first = heading?.firstChild
    const text = first && first.nodeType === Node.TEXT_NODE ? first.textContent : heading?.textContent
    return (text ?? el.id).trim()
  }

  /** The card's own tone, or the worst of what it holds. */
  function toneOf(el: HTMLElement): Entry['tone'] {
    if (el.matches('.tone-crit') || el.querySelector('.tone-crit, .chip.bad')) return 'crit'
    if (el.matches('.tone-wait') || el.querySelector('.tone-wait')) return 'wait'
    return null
  }

  function rebuild() {
    const found = cards()
    const next = found.map((el) => ({ id: el.id, title: titleOf(el), tone: toneOf(el) }))
    if (JSON.stringify(next) !== JSON.stringify(entries)) entries = next
    observeAll(found)
  }

  const reduced = () => typeof matchMedia !== 'undefined' && matchMedia('(prefers-reduced-motion: reduce)').matches

  /** Scroll to a card, focus its heading, and say so in the address. */
  async function jump(id: string, write = true) {
    const el = container.querySelector<HTMLElement>(`#${CSS.escape(id)}`)
    if (!el) return
    el.scrollIntoView({ behavior: reduced() ? 'auto' : 'smooth', block: 'start' })
    const heading = el.querySelector<HTMLElement>('h2, h3') ?? el
    if (!heading.hasAttribute('tabindex')) heading.setAttribute('tabindex', '-1')
    heading.focus({ preventScroll: true })
    current = id
    if (write) router.replace(`${router.path}${router.search}#${section}/${id}`)
  }

  // Which card is in view: the topmost one crossing the band under the
  // sticky tabs.
  const visible = new Set<string>()
  let io: IntersectionObserver | null = null
  function observeAll(found: HTMLElement[]) {
    if (typeof IntersectionObserver === 'undefined') return
    io?.disconnect()
    visible.clear()
    io = new IntersectionObserver(
      (seen) => {
        for (const e of seen) {
          if (e.isIntersecting) visible.add(e.target.id)
          else visible.delete(e.target.id)
        }
        const first = entries.find((entry) => visible.has(entry.id))
        if (first) current = first.id
      },
      { rootMargin: '-80px 0px -55% 0px' },
    )
    for (const el of found) io.observe(el)
  }

  // Rebuilt when the cards change: the node picker, a card that appears
  // once its data is read, a row that turns crit.
  let queued = false
  const mo = new MutationObserver(() => {
    if (queued) return
    queued = true
    requestAnimationFrame(() => {
      queued = false
      rebuild()
    })
  })
  $effect(() => {
    const el = container
    untrack(rebuild)
    mo.observe(el, { childList: true, subtree: true, attributes: true, attributeFilter: ['class'] })
    return () => mo.disconnect()
  })
  onDestroy(() => {
    mo.disconnect()
    io?.disconnect()
  })

  // The address's card, once it is rendered; an unknown one leaves the tab
  // at the top.
  $effect(() => {
    const want = card
    if (!want || want === arrived) return
    if (!entries.some((entry) => entry.id === want)) return
    untrack(() => {
      arrived = want
      tick().then(() => {
        jump(want, false)
        hold(want)
      })
    })
  })

  // Cards above the one the address named are still reading their data when
  // it is scrolled to, and push it down as they grow. Keep it at the top until
  // the page stops growing, or the operator scrolls for themselves.
  let release: (() => void) | null = null
  function hold(id: string) {
    release?.()
    if (typeof ResizeObserver === 'undefined') return
    const el = container.querySelector<HTMLElement>(`#${CSS.escape(id)}`)
    if (!el) return
    const ro = new ResizeObserver(() => el.scrollIntoView({ block: 'start' }))
    const stop = () => release?.()
    const events = ['wheel', 'touchstart', 'keydown', 'pointerdown'] as const
    const timer = setTimeout(stop, 4000)
    release = () => {
      ro.disconnect()
      clearTimeout(timer)
      for (const e of events) window.removeEventListener(e, stop)
      release = null
    }
    for (const e of events) window.addEventListener(e, stop, { passive: true, once: true })
    ro.observe(container)
  }
  onDestroy(() => release?.())
</script>

{#if entries.length > 1}
  <nav class="index" aria-label="On this page">
    <ul>
      {#each entries as entry (entry.id)}
        <li>
          <a
            href="#{section}/{entry.id}"
            class:now={current === entry.id}
            class="tone-{entry.tone ?? 'none'}"
            aria-current={current === entry.id ? 'location' : undefined}
            onclick={(event) => {
              event.preventDefault()
              jump(entry.id)
            }}>{entry.title}</a
          >
        </li>
      {/each}
    </ul>
  </nav>
  <label class="pick jump">
    Jump to
    <select
      class="select"
      value={current ?? ''}
      onchange={(event) => {
        const id = (event.currentTarget as HTMLSelectElement).value
        if (id) jump(id)
      }}
    >
      <option value="" disabled>a card</option>
      {#each entries as entry (entry.id)}
        <option value={entry.id}>{entry.title}{entry.tone === 'crit' ? ' · needs attention' : ''}</option>
      {/each}
    </select>
  </label>
{/if}

<style>
  .index {
    display: none;
  }
  .jump {
    justify-self: start;
  }
  @media (min-width: 1100px) {
    .index {
      display: block;
      position: sticky;
      top: 64px;
      max-height: calc(100vh - 80px);
      overflow-y: auto;
    }
    .jump {
      display: none;
    }
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
  }
  a {
    display: block;
    padding: 4px 10px;
    font: 13px/1.35 var(--sans);
    color: var(--ink2);
    text-decoration: none;
    box-shadow: inset 3px 0 0 transparent;
  }
  a:hover {
    color: var(--ink);
  }
  /* The card in view: its background, so a tone's bar can stay beside it. */
  a.now {
    color: var(--ink);
    background: var(--s1);
    box-shadow: inset 3px 0 0 var(--acc);
  }
  a.tone-crit {
    box-shadow: inset 3px 0 0 var(--crit);
  }
  a.tone-wait {
    box-shadow: inset 3px 0 0 var(--wait);
  }
</style>
