<script lang="ts">
  // A session's kind (plan, execute, review), and on hover, keyboard focus or
  // a tap, what that session may and may not do. The lines are the node's own
  // answer, summarised by the same function the authority panel opens with,
  // and the popover links to that panel for grants, policy and limits in full.
  import { untrack } from 'svelte'
  import { api } from '../lib/api'
  import { authorityLines, type AuthorityLine } from '../lib/authorityLines'

  let { id, phase }: { id: string; phase: string } = $props()

  const popId = $derived(`kind-pop-${id}`)
  let open = $state(false)
  let lines = $state<AuthorityLine[] | null>(null)
  let error = $state<string | null>(null)
  let loading = false
  let root = $state<HTMLElement | null>(null)
  let pop = $state<HTMLElement | null>(null)
  // How far left the popover moves so its right edge stays 16px inside the
  // window: a chip late on a phone's line would otherwise push it off the
  // edge and widen the page.
  let shift = $state(0)

  async function load() {
    if (lines || loading) return
    loading = true
    error = null
    try {
      lines = authorityLines(await api.sessionAuthority(id), phase)
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      loading = false
    }
  }

  // Read when first asked for, not with the page: it costs the node a policy
  // and a broker read.
  function show() {
    open = true
    void load()
  }

  function hide() {
    open = false
  }

  function onfocusout(e: FocusEvent) {
    if (!root?.contains(e.relatedTarget as Node | null)) hide()
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'Escape' && open) {
      e.stopPropagation()
      hide()
    }
  }

  $effect(() => {
    void lines
    void error
    if (!open || !pop) return
    // Measured where it would sit unshifted: the shift now applied added back.
    const now = untrack(() => shift)
    const r = pop.getBoundingClientRect()
    const over = r.right + now - (document.documentElement.clientWidth - 16)
    shift = Math.max(0, Math.min(over, r.left + now - 16))
  })

  // A tap anywhere else closes it; a tap on the chip itself toggles it.
  $effect(() => {
    if (!open) return
    const outside = (e: PointerEvent) => {
      if (root && !root.contains(e.target as Node)) hide()
    }
    document.addEventListener('pointerdown', outside)
    return () => document.removeEventListener('pointerdown', outside)
  })

  function onpointerup(e: PointerEvent) {
    // Hover already opened it for a mouse; a touch or pen tap toggles.
    if (e.pointerType === 'mouse') return
    if (open) hide()
    else show()
  }
</script>

<!-- The chip is the control; the wrapper only keeps the popover open while
     the pointer or focus is anywhere inside it, its link included. -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<span
  class="kind"
  bind:this={root}
  role="group"
  onmouseenter={show}
  onmouseleave={hide}
  {onfocusout}
  {onkeydown}
>
  <span
    class="chip"
    tabindex="0"
    role="button"
    aria-expanded={open}
    aria-describedby={popId}
    onfocus={show}
    {onpointerup}>{phase}</span
  >
  <span class="popover" id={popId} role="tooltip" hidden={!open} bind:this={pop} style:left={shift ? `${-shift}px` : null}>
    <h3>What {phase === 'execute' ? 'an' : 'a'} {phase} session may do</h3>
    {#if error}
      <p class="err">{error}</p>
    {:else if !lines}
      <p class="dim">Reading the node's policy and grants…</p>
    {:else}
      <ul>
        {#each lines as line (line.text)}
          <li class:y={line.may} class:n={!line.may}>
            <span class="mark" aria-label={line.may ? 'may' : 'may not'}>{line.may ? '✓' : '✗'}</span>{line.text}
          </li>
        {/each}
      </ul>
    {/if}
    <a class="lnk" href="#authority" onclick={hide}>Grants, policy and limits in full</a>
  </span>
</span>

<style>
  .kind {
    position: relative;
    display: inline-flex;
  }
  .chip {
    cursor: default;
  }
  .chip:focus-visible {
    outline: 2px solid var(--ink);
    outline-offset: 2px;
  }
  .kind > .popover {
    position: absolute;
    top: calc(100% + 6px);
    left: 0;
    z-index: 30;
    width: max-content;
    max-width: min(360px, calc(100vw - 32px));
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font: 12.5px/1.4 var(--sans);
    color: var(--ink);
    white-space: normal;
    text-align: left;
  }
  .kind > .popover[hidden] {
    display: none;
  }
  h3 {
    margin: 0;
    font: 11.5px var(--mono);
    color: var(--dim);
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  li {
    display: grid;
    grid-template-columns: 14px minmax(0, 1fr);
    gap: 6px;
    overflow-wrap: anywhere;
  }
  .mark {
    font-family: var(--mono);
  }
  li.y .mark {
    color: var(--ok);
  }
  li.n .mark {
    color: var(--crit);
  }
  .kind > .popover > a {
    align-self: flex-start;
  }
  .err {
    margin: 0;
    color: var(--crit);
  }
  .dim {
    margin: 0;
    color: var(--dim);
  }
</style>
