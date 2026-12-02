<script lang="ts">
  // A section's heading. The default is `.h4`: the heading, with a count or
  // short detail in mono after it and anything right-aligned (links, a
  // filter) in `aside`. `variant="pill"` is the one Home's lanes and the
  // transcript's turns use: the heading as a mono pill, `detail` as its
  // count, a rule (`rule` dashed or solid) to the right edge, then a `hint`
  // and the `aside`.
  import type { Snippet } from 'svelte'

  let {
    detail,
    aside,
    children,
    variant = 'h4',
    rule = 'dashed',
    hint = '',
    tag = 'h2',
    id,
    class: extra = '',
  }: {
    detail?: string | number
    aside?: Snippet
    children?: Snippet
    variant?: 'h4' | 'pill'
    /** The pill's rule. */
    rule?: 'dashed' | 'solid'
    /** The pill's quiet note before the aside; hidden on a phone. */
    hint?: string
    /** The pill's element: a heading, or a span where it heads no section. */
    tag?: 'h2' | 'h3' | 'span'
    id?: string
    /** More classes, for the page's own spacing. */
    class?: string
  } = $props()
</script>

{#if variant === 'pill'}
  <div class="tr-sec {extra}" {id}>
    <svelte:element this={tag} class="tr-pill">{@render children?.()}</svelte:element>
    {#if detail !== undefined && detail !== ''}<span class="tr-n">{detail}</span>{/if}
    <span class="tr-rule" class:solid={rule === 'solid'} aria-hidden="true"></span>
    {#if hint}<span class="tr-hint">{hint}</span>{/if}
    {#if aside}<span class="tr-acts">{@render aside()}</span>{/if}
  </div>
{:else}
  <div class="h4 {extra}" {id}>
    {@render children?.()}{#if detail !== undefined && detail !== ''}{' '}<b>{detail}</b>{/if}
    {#if aside}<span class="tr-aside">{@render aside()}</span>{/if}
  </div>
{/if}

<style>
  .tr-aside {
    margin-left: auto;
    display: flex;
    gap: 14px;
    align-items: baseline;
    font: 12.5px var(--sans);
    letter-spacing: 0;
    text-transform: none;
  }
  .tr-sec {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }
  .tr-pill {
    margin: 0;
    font: 700 12px var(--mono);
    color: var(--ink);
    background: var(--s2);
    padding: 3px 8px;
    border-radius: 4px;
    white-space: nowrap;
  }
  .tr-n {
    font: 12px var(--mono);
    color: var(--ink2);
  }
  .tr-rule {
    flex: 1;
    min-width: 12px;
    border-top: 1px dashed var(--rule);
  }
  .tr-rule.solid {
    border-top-style: solid;
  }
  .tr-hint {
    font: 11.5px var(--mono);
    color: var(--dim);
    text-align: right;
  }
  .tr-acts {
    white-space: nowrap;
    display: flex;
    gap: 14px;
    align-items: baseline;
    font: 12.5px var(--sans);
  }
  .tr-acts :global(.lnk) {
    font-size: 12.5px;
  }
  @media (max-width: 700px) {
    .tr-hint {
      display: none;
    }
    .tr-sec {
      flex-wrap: wrap;
      row-gap: 0;
    }
    .tr-acts {
      gap: 12px;
    }
  }
</style>
