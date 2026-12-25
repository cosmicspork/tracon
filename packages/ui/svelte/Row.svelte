<script lang="ts">
  // A list line: the row (a link, a button, or plain when it does neither)
  // with an optional lead (a status dot, an icon), its content, and side
  // buttons after it. The row takes what the side buttons leave, all of the
  // line when there are none. State reads as the lead or a 3px bar plus a
  // wash, never an outline.
  import type { Snippet } from 'svelte'

  let {
    href,
    external = false,
    onclick,
    title,
    expanded,
    off = false,
    tone,
    gap = 12,
    minHeight,
    lead,
    actions,
    children,
  }: {
    /** A link to open. */
    href?: string
    /** The link leaves for another site: it opens in a new tab, with no way back to this page. */
    external?: boolean
    /** Or what a click does, making the row a button. */
    onclick?: (event: MouseEvent) => void
    title?: string
    /** For a row that opens something under it: aria-expanded. */
    expanded?: boolean
    /** Not available: dimmed, and neither link nor button. */
    off?: boolean
    /** The row's state, as a 3px bar plus a wash (base.css's `.tone-*`). */
    tone?: 'wait' | 'run' | 'ok' | 'crit' | 'dim' | 'none'
    /** Space between the lead and the content, in px. */
    gap?: number
    /** A floor for the row's height, in px. */
    minHeight?: number
    lead?: Snippet
    /** Side buttons (`SideButton`), after the row. */
    actions?: Snippet
    children?: Snippet
  } = $props()

  const toned = $derived(tone ? `tr-row tone-${tone}` : 'tr-row')
  const style = $derived(`gap: 0 ${gap}px;${minHeight ? ` min-height: ${minHeight}px;` : ''}`)
</script>

<div class="tr-line">
  {#if href && !off}
    <a class={toned} {href} target={external ? '_blank' : undefined} rel={external ? 'noopener noreferrer' : undefined} {title} {style}>{@render lead?.()}{@render children?.()}</a>
  {:else if onclick && !off}
    <button class={toned} type="button" {onclick} {title} aria-expanded={expanded} {style}
      >{@render lead?.()}{@render children?.()}</button
    >
  {:else}
    <div class={toned} class:off {title} aria-disabled={off || undefined} {style}>{@render lead?.()}{@render children?.()}</div>
  {/if}
  {@render actions?.()}
</div>

<style>
  .tr-line {
    display: flex;
    align-items: stretch;
    gap: 4px;
    min-width: 0;
  }
  .tr-row {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    padding: 10px 14px;
    border: 0;
    border-radius: 4px;
    color: inherit;
    font: inherit;
    text-align: left;
    text-decoration: none;
  }
  /* Without specificity, so a tone's bar and wash win over the plain ground. */
  :where(.tr-row) {
    background: var(--s1);
  }
  button.tr-row {
    cursor: pointer;
  }
  a.tr-row:hover,
  button.tr-row:hover {
    background: var(--s2);
  }
  .tr-row.off {
    color: var(--dim);
  }
</style>
