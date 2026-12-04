<script lang="ts">
  import { getContext, type Snippet } from 'svelte'
  import Help from '../Help.svelte'
  import { SCOPE_KEY } from './Scope.svelte'

  let {
    title,
    note,
    tone,
    scope,
    actions,
    children,
  }: {
    title: string
    note?: string
    /** What the card applies to, when not its tab's (`Scope`). */
    scope?: string
    tone?: 'acc' | 'crit'
    actions?: Snippet
    children?: Snippet
  } = $props()
  const tabScope = getContext<(() => string) | undefined>(SCOPE_KEY)
  /** What this card applies to: every node, a channel's nodes, a node, this device. */
  const applies = $derived(scope ?? tabScope?.() ?? null)
</script>

<section class="card" class:acc={tone === 'acc'} class:crit={tone === 'crit'}>
  <header>
    <h3>{title}{#if note}{' '}<Help label="About {title}">{note}</Help>{/if}{#if applies}<small class="applies">{applies}</small>{/if}</h3>
    {#if actions}<div class="actions">{@render actions()}</div>{/if}
  </header>
  {@render children?.()}
</section>

<style>
  .card {
    display: grid;
    gap: 12px;
    align-content: start;
    min-width: 0;
    background: var(--s1);
    border-radius: 6px;
    padding: 16px 18px;
  }
  .card.acc {
    box-shadow: inset 3px 0 0 var(--acc);
  }
  .card.crit {
    box-shadow: inset 3px 0 0 var(--crit);
  }
  header {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: baseline;
    gap: 4px 12px;
  }
  h3 {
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
    justify-self: end;
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 6px 12px;
  }
  .card > :global(:is(button, .btn, .lnk)) {
    justify-self: start;
  }
  .card :global(.empty) {
    background: var(--s2);
  }
  @media (max-width: 700px) {
    .card {
      padding: 14px;
    }
  }
</style>
