<script lang="ts">
  // The plan a plan session wrote (`plan_write`), whole, with the actions it
  // is decided by beneath it. The agent's Markdown, read as its messages are:
  // nothing fetched, embedded HTML escaped. It is changed by messaging the
  // session, not here.
  import type { Snippet } from 'svelte'
  import { SectionHeader } from '@tracon/ui/svelte'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { renderMessage } from '../lib/markdown'
  import type { SessionPlan } from '../lib/types'

  let { plan, actions }: { plan: SessionPlan; actions?: Snippet } = $props()
</script>

<section class="plan" aria-label="The plan" data-testid="session-plan">
  <SectionHeader variant="pill">plan · written {formatAge(plan.written_ms, clock.now)} ago</SectionHeader>
  <!-- A long plan scrolls in place, so what is done with it stays near. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex (a scrolling region is reached by keyboard) -->
  <article class="body md" tabindex="0" aria-label="Plan text">{@html renderMessage(plan.body)}</article>
  {#if actions}<div class="actions">{@render actions()}</div>{/if}
</section>

<style>
  .plan {
    display: grid;
    gap: 10px;
    margin: 12px 0;
    min-width: 0;
  }
  .body {
    overflow: auto;
    max-height: 60vh;
    overflow-wrap: anywhere;
    background: var(--s1);
    border: 1px solid var(--rule);
    border-radius: 6px;
    padding: 12px 14px;
    line-height: 1.55;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 14px;
  }
  .md > :global(:first-child) {
    margin-top: 0;
  }
  .md > :global(:last-child) {
    margin-bottom: 0;
  }
  .md :global(p),
  .md :global(ul),
  .md :global(ol),
  .md :global(blockquote),
  .md :global(pre),
  .md :global(table) {
    margin: 0 0 0.8em;
  }
  .md :global(ul),
  .md :global(ol) {
    padding-left: 2.5ch;
  }
  .md :global(h1),
  .md :global(h2),
  .md :global(h3),
  .md :global(h4) {
    font-size: 1em;
    font-weight: 600;
    margin: 1.1em 0 0.4em;
  }
  .md :global(h1),
  .md :global(h2) {
    font-size: 1.12em;
  }
  .md :global(code) {
    font: 0.9em var(--mono);
    background: var(--s2);
    border-radius: 3px;
    padding: 0 3px;
  }
  .md :global(pre) {
    background: var(--s2);
    border-radius: 4px;
    padding: 8px 10px;
    overflow-x: auto;
  }
  .md :global(pre code) {
    background: none;
    padding: 0;
    overflow-wrap: normal;
  }
  .md :global(table) {
    display: block;
    max-width: 100%;
    overflow-x: auto;
    border-collapse: collapse;
  }
  .md :global(th),
  .md :global(td) {
    border: 1px solid var(--rule);
    padding: 2px 8px;
    text-align: left;
  }
  .md :global(blockquote) {
    border-left: 2px solid var(--rule);
    padding-left: 1.5ch;
    color: var(--ink2);
  }
  .md :global(a) {
    color: var(--acc);
  }
</style>
