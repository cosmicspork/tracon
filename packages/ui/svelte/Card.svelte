<script lang="ts" module>
  /**
   * The context key a page sets (to a function returning a label) to say
   * what the cards inside it apply to: every node, a channel, a node, this
   * device. The page says it once; a card shows its own `scope` only where
   * it differs from the page's.
   */
  export const CARD_SCOPE = Symbol('tracon-card-scope')
</script>

<script lang="ts">
  // A titled group of settings or facts, one per concern: base.css's .card
  // with its head. `note` is the title's help, `scope` what it applies to,
  // `actions` the head's right-hand side. `tone` marks its state as a Row's
  // does, with the bar and the wash, never a coloured border.
  import { getContext, type Snippet } from 'svelte'
  import Help from './Help.svelte'
  import type { RowTone } from './index.js'

  let {
    id,
    title,
    note,
    tone,
    scope,
    actions,
    children,
  }: {
    /** The section's id, for a link or an in-page index to name it by. */
    id?: string
    title: string
    note?: string
    /** What the card applies to, when not the page's (`CARD_SCOPE`): shown only where it differs. */
    scope?: string
    tone?: RowTone
    actions?: Snippet
    children?: Snippet
  } = $props()
  const pageScope = getContext<(() => string) | undefined>(CARD_SCOPE)
  const applies = $derived(scope && scope !== pageScope?.() ? scope : null)
</script>

<section {id} class="card tcard {tone ? `tone-${tone}` : ''}">
  <header>
    <h3>{title}{#if note}{' '}<Help label="About {title}">{note}</Help>{/if}{#if applies}<small class="applies">{applies}</small>{/if}</h3>
    {#if actions}<div class="actions">{@render actions()}</div>{/if}
  </header>
  {@render children?.()}
</section>

<style>
  .tcard {
    gap: 12px;
    align-content: start;
    padding: 16px 18px;
  }
  /* The actions wrap under the title rather than squeeze it to a few letters. */
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 12px;
  }
  h3 {
    flex: 1 1 auto;
    min-width: min(100%, 10rem);
    margin: 0;
    font: 600 14.5px/1.3 var(--sans);
    color: var(--ink);
  }
  .applies {
    margin-left: 8px;
    font: 400 11.5px var(--mono);
    color: var(--dim);
  }
  .actions {
    margin-left: auto;
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 6px 12px;
  }
  .tcard > :global(:is(button, .btn, .lnk)) {
    justify-self: start;
  }
  .tcard :global(.empty) {
    background: var(--s2);
  }
  @media (max-width: 700px) {
    .tcard {
      padding: 14px;
    }
  }
</style>
