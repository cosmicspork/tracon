<script lang="ts" generics="T extends BloomItem">
  // A phone's navigation: one round mark in the thumb corner. Pressing it
  // fans the items out on a 90° arc; the operator slides toward one and lets
  // go. A quick tap leaves the fan open, where the petals are ordinary links.
  // The geometry, the hit test and the release rules are bloom.ts's.
  import type { Snippet } from 'svelte'
  import {
    bloomHit,
    bloomRadius,
    bloomRelease,
    CANCEL_RADIUS,
    handAngle,
    MARK,
    petalPosition,
    type BloomItem,
    type Side,
  } from '../bloom'

  let {
    items,
    side = 'right',
    dot = false,
    onselect,
    icon,
    open = $bindable(false),
  }: {
    items: T[]
    side?: Side
    /** Something waits on the operator: the mark carries the amber dot too. */
    dot?: boolean
    /** Called with the item a release or a tap chose; without it, the link is followed. */
    onselect?: (item: T) => void
    /** Draws an item's icon inside its petal. */
    icon?: Snippet<[T]>
    open?: boolean
  } = $props()

  let width = $state(typeof window === 'undefined' ? 390 : window.innerWidth)
  let selected = $state(-1)
  let held = $state(false)
  let pointer: { id: number; t0: number; left: boolean; wasOpen: boolean } | null = null
  let mark: HTMLButtonElement | undefined = $state()

  const radius = $derived(bloomRadius(width))
  const plan = $derived(items.map((item, i) => ({ item, ...petalPosition(i, items.length, radius, side) })))
  const hand = $derived(handAngle(selected, items.length, side))

  function close() {
    open = false
    selected = -1
  }

  function choose(item: T) {
    close()
    if (onselect) onselect(item)
    else location.assign(item.href)
  }

  function select(i: number) {
    if (i === selected) return
    selected = i
    if (i >= 0) {
      try {
        navigator.vibrate?.(8)
      } catch {
        /* not offered */
      }
    }
  }

  function offset(e: PointerEvent): { dx: number; dy: number } {
    const box = mark!.getBoundingClientRect()
    return { dx: e.clientX - (box.left + box.width / 2), dy: e.clientY - (box.top + box.height / 2) }
  }

  function down(e: PointerEvent) {
    e.preventDefault()
    try {
      mark?.setPointerCapture(e.pointerId)
    } catch {
      /* a synthetic pointer */
    }
    pointer = { id: e.pointerId, t0: performance.now(), left: false, wasOpen: open }
    held = true
    open = true
  }

  function move(e: PointerEvent) {
    if (!pointer || e.pointerId !== pointer.id) return
    const { dx, dy } = offset(e)
    if (Math.hypot(dx, dy) >= CANCEL_RADIUS) pointer.left = true
    select(bloomHit(dx, dy, items.length, side))
  }

  function up(e: PointerEvent, cancelled: boolean) {
    if (!pointer || e.pointerId !== pointer.id) return
    const p = pointer
    pointer = null
    held = false
    const what = bloomRelease({
      selected,
      pressMs: performance.now() - p.t0,
      leftCircle: p.left,
      wasOpen: p.wasOpen,
      cancelled,
    })
    if (what === 'navigate') choose(items[selected])
    else if (what === 'open') selected = -1
    else close()
  }

  // A keyboard activation arrives as a click with no pointer behind it.
  function click(e: MouseEvent) {
    if (e.detail === 0) {
      open = !open
      selected = -1
    }
  }

  function key(e: KeyboardEvent) {
    if (e.key === 'Escape' && open) {
      close()
      mark?.focus()
    }
  }

  function follow(e: MouseEvent, item: T) {
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return
    e.preventDefault()
    choose(item)
  }
</script>

<svelte:window bind:innerWidth={width} onkeydown={key} />

<div
  class="tr-bloom"
  class:open
  class:held
  class:left={side === 'left'}
  style="--mark: {MARK.size}px; --mark-side: {MARK.offsetSide}px; --mark-bottom: {MARK.offsetBottom}px"
>
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions (Escape closes it too) -->
  <div class="scrim" onclick={close}></div>
  <div class="origin">
    {#each plan as p, i (p.item.key)}
      <span class="label" class:sel={selected === i} style="--lx: {p.label.x}px; --ly: {p.label.y}px; --d: {i * 22 + 40}ms" aria-hidden="true"
        >{p.item.label.toLowerCase()}</span
      >
      <a
        class="petal"
        class:sel={selected === i}
        class:here={p.item.current}
        class:more={p.item.more}
        href={p.item.href}
        aria-label={p.item.label}
        aria-current={p.item.current ? 'page' : undefined}
        inert={!open}
        style="--tx: {p.petal.x}px; --ty: {p.petal.y}px; --d: {i * 22}ms"
        onclick={(e) => follow(e, p.item)}
        >{@render icon?.(p.item)}{#if p.item.dot}<i class="dot"></i>{/if}</a
      >
    {/each}
    <button
      bind:this={mark}
      class="mark"
      type="button"
      aria-label="Navigate"
      aria-expanded={open}
      onpointerdown={down}
      onpointermove={move}
      onpointerup={(e) => up(e, false)}
      onpointercancel={(e) => up(e, true)}
      oncontextmenu={(e) => e.preventDefault()}
      onclick={click}
    >
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <circle cx="12" cy="12" r="9" />
        <path class="hand" d="M12 12V3.5" style="transform: rotate({hand}deg)" />
        <circle class="hub" cx="12" cy="12" r="1.4" />
      </svg>
      {#if dot}<i class="dot"></i>{/if}
    </button>
  </div>
</div>

<style>
  .tr-bloom {
    position: fixed;
    inset: 0;
    pointer-events: none;
    z-index: 30;
  }
  .scrim {
    position: absolute;
    inset: 0;
    background: color-mix(in srgb, var(--bg) 80%, transparent);
    backdrop-filter: blur(2px);
    -webkit-backdrop-filter: blur(2px);
    opacity: 0;
    transition: opacity 0.18s;
  }
  .open .scrim {
    opacity: 1;
    pointer-events: auto;
  }
  /* Everything hangs off a zero-size origin at the mark's centre. */
  .origin {
    position: absolute;
    width: 0;
    height: 0;
    right: calc(var(--mark-side) + var(--mark) / 2);
    bottom: calc(var(--mark-bottom) + var(--mark) / 2 + env(safe-area-inset-bottom, 0px) + var(--dock, 0px));
    transition: bottom 0.18s;
  }
  .left .origin {
    right: auto;
    left: calc(var(--mark-side) + var(--mark) / 2);
  }
  .mark {
    position: absolute;
    left: calc(var(--mark) / -2);
    top: calc(var(--mark) / -2);
    width: var(--mark);
    height: var(--mark);
    border-radius: 50%;
    border: 0;
    padding: 0;
    background: var(--acc);
    color: var(--acc-ink);
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.35);
    cursor: pointer;
    pointer-events: auto;
    display: grid;
    place-items: center;
    touch-action: none;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
    transition: transform 0.18s;
  }
  .held .mark {
    transform: scale(0.94);
  }
  .mark svg {
    width: 30px;
    height: 30px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.7;
    stroke-linecap: round;
    pointer-events: none;
  }
  .mark .hub {
    fill: currentColor;
    stroke: none;
  }
  .hand {
    transform-origin: 12px 12px;
    transition: transform 0.12s ease-out;
  }
  .dot {
    position: absolute;
    border-radius: 50%;
    background: var(--wait);
  }
  .mark .dot {
    top: 1px;
    right: 1px;
    width: 11px;
    height: 11px;
    box-shadow: 0 0 0 2px var(--bg);
  }
  .petal {
    position: absolute;
    left: -24px;
    top: -24px;
    width: 48px;
    height: 48px;
    border-radius: 50%;
    border: 1px solid var(--rule);
    background: var(--s2);
    color: var(--ink2);
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.3);
    display: grid;
    place-items: center;
    opacity: 0;
    pointer-events: none;
    text-decoration: none;
    transform: translate(0, 0) scale(0.4);
    transition:
      transform 0.2s cubic-bezier(0.2, 0.9, 0.3, 1.15),
      opacity 0.12s,
      background 0.08s,
      color 0.08s;
    transition-delay: var(--d, 0ms);
  }
  .open .petal {
    opacity: 1;
    pointer-events: auto;
    transform: translate(var(--tx), var(--ty)) scale(1);
  }
  .petal :global(svg),
  .petal :global(img) {
    width: 19px;
    height: 19px;
  }
  .petal :global(svg) {
    stroke: currentColor;
    fill: none;
    stroke-width: 1.7;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .petal.here {
    color: var(--ink);
    border-color: var(--acc);
  }
  .petal.more {
    border-style: dashed;
  }
  .open .petal.sel,
  .open:not(.held) .petal:hover {
    transform: translate(var(--tx), var(--ty)) scale(1.22);
    transition-delay: 0ms;
    z-index: 1;
    background: var(--acc);
    color: var(--acc-ink);
    border-color: var(--acc);
  }
  .petal .dot {
    top: 2px;
    right: 2px;
    width: 7px;
    height: 7px;
  }
  .label {
    position: absolute;
    left: 0;
    top: 0;
    padding: 2px 8px;
    border-radius: 999px;
    white-space: nowrap;
    background: var(--s1);
    border: 1px solid var(--rule);
    color: var(--ink2);
    font: 11px var(--mono);
    opacity: 0;
    transform: translate(-50%, -50%);
    transition:
      opacity 0.12s,
      transform 0.2s;
    transition-delay: var(--d, 0ms);
  }
  .open .label {
    opacity: 1;
    transform: translate(-50%, -50%) translate(var(--lx), var(--ly));
  }
  .open .label.sel {
    background: var(--acc);
    border-color: var(--acc);
    color: var(--acc-ink);
    transition-delay: 0ms;
  }
  @media (prefers-reduced-motion: reduce) {
    .scrim,
    .origin,
    .mark,
    .hand,
    .petal,
    .label {
      transition: none;
    }
  }
</style>
