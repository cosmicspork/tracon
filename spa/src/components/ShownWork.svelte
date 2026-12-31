<script lang="ts">
  import { Help } from '@tracon/ui/svelte'
  // What an agent showed of its work (`show_work`): its own page, or plain
  // files such as screenshots, with an optional caption. Prose alone, from
  // before a capture was required, folds to one row. The capture is the agent's; the commit, the stale
  // mark and the checks beside it are the node's. A page only ever renders on
  // the isolated preview origin, sandboxed and with no network. A proposal is
  // shown the same way under a heading of its own, labelled as layouts or
  // flows to choose from rather than an account of work done.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { renderWithoutFetching } from '../lib/markdown'
  import { router } from '../lib/router.svelte'
  import { formatTag, orderForReview, splitShown } from '../lib/shown'
  import type { ShownWork } from '../lib/types'

  let {
    items,
    onReview = false,
    reviewer = null,
    node = '',
  }: {
    items: ShownWork[]
    /** On a review, staleness is against its candidate; a session has none. */
    onReview?: boolean
    /** The review session's id: what it showed is marked as the reviewer's. */
    reviewer?: string | null
    /** The peer it was shown on, which keeps its pages; empty is this node. */
    node?: string
  } = $props()

  const split = $derived(splitShown(onReview ? orderForReview(items) : items))

  /** Preview URLs for the pages opened in place, by shown-work id. */
  let opened = $state<Record<string, string>>({})
  let failed = $state<Record<string, string>>({})

  async function open(item: ShownWork) {
    if (!item.document_slug) return
    try {
      const preview = await api.previewShown(item.channel, item.document_slug, node)
      opened[item.id] = preview.url
    } catch (cause) {
      failed[item.id] = cause instanceof Error ? cause.message : String(cause)
    }
  }

  function size(bytes: number): string {
    if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`
    if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`
    return `${bytes} B`
  }

  /**
   * A stale item on a review is folded to one line and read after the current
   * ones, so what applies to the candidate takes the space. A link to the item
   * itself still lands open.
   */
  function folded(item: ShownWork): boolean {
    return onReview && (item.stale || textOnly(item))
  }

  /** Prose with no capture, recorded before `show_work` needed one. */
  function textOnly(item: ShownWork): boolean {
    return item.format === 'markdown' && !item.document_slug
  }

  /** Who showed it, in a word: the reviewer, a harness's lane, or the agent. */
  function who(item: ShownWork): string {
    if (reviewer && item.session_id === reviewer) return 'the reviewer'
    return item.lane ?? 'the agent'
  }

  function passed(check: ShownWork['checks'][number]): boolean {
    return check.outcome === 'passed' || (check.outcome === 'reused' && check.source_outcome === 'passed')
  }
</script>

{#snippet tags(item: ShownWork)}
  {#if reviewer && item.session_id === reviewer}
    <span class="tag" title="shown by the review session, at the candidate it exercised">reviewer</span>
  {/if}
  {#if item.proposal}
    <span class="tag proposal" title="layouts or flows proposed for you to choose from, not an account of work done">proposal</span>
  {/if}
  <span class="tag">{formatTag(item)}</span>
{/snippet}

{#snippet head(item: ShownWork)}
  <header>
    <b>{item.title}</b>
    {@render tags(item)}
    <span title={item.head_sha}>at <code>{item.head_sha.slice(0, 8)}</code></span>
    <span class="mono dim">{formatAge(item.created_ms, clock.now)}</span>
  </header>
{/snippet}

{#snippet checks(item: ShownWork)}
  <p class="checks">
    {#if item.checks.length}
      checks the node ran at this commit:
      {#each item.checks as check, i (i)}
        <span class:ok={passed(check)} class:bad={!passed(check) && check.outcome !== 'running'}>{passed(check) ? '✓' : check.outcome === 'running' ? '…' : '✗'} {#if check.command}<code>{check.command}</code>{:else}command not recorded{/if}</span>
      {/each}
    {:else}
      no required checks ran at this commit
    {/if}
  </p>
{/snippet}

{#snippet body(item: ShownWork)}
  {#if item.markdown.trim()}
    <div class="md">{@html renderWithoutFetching(item.markdown)}</div>
  {/if}
  {#if item.document_slug}
    <div class="actions">
      {#if item.format === 'html' && !opened[item.id]}
        <button class="lnk" onclick={() => open(item)}>Open here</button>
      {/if}
      <a href="/shown/{item.channel}/{item.document_slug}{node ? `?node=${encodeURIComponent(node)}` : ''}">{item.format === 'html' ? 'Open full size' : 'Open the files'}</a>
    </div>
    {#if failed[item.id]}
      <p class="crit">Could not load the isolated preview: {failed[item.id]}</p>
    {/if}
    {#if opened[item.id]}
      <iframe title={item.title} src={opened[item.id]} sandbox="allow-scripts"></iframe>
    {/if}
    <details class="files">
      <summary>{item.files.length} {item.files.length === 1 ? 'file' : 'files'}</summary>
      <ul>
        {#each item.files as file (file.path)}
          <li><code>{file.path}</code> <small>{size(file.size_bytes)}</small></li>
        {/each}
      </ul>
    </details>
  {/if}
{/snippet}

{#snippet list(shown: ShownWork[])}
  {#each shown as item (item.id)}
    {#if folded(item)}
      <!-- One line until opened: the title, where it was shown and that it is
           stale. Why it is stale, and the rest, read once it is opened. -->
      <article id="shown-{item.id}" class:stale={item.stale} class="folded">
        <details class="fold" open={router.hash === `#shown-${item.id}`}>
          <summary>
            <b>{item.title}</b>
            <span class="sep">·</span>
            <span>{who(item)}</span>
            <span class="sep">·</span>
            <span title={item.head_sha}>at <code>{item.head_sha.slice(0, 8)}</code></span>
            {#if item.stale}
              <span class="sep">·</span>
              <span class="chip warn">stale</span>
            {/if}
          </summary>
          <div class="body">
            {@render body(item)}
            <footer>
              <p class="tags">{@render tags(item)} <span class="mono dim">{formatAge(item.created_ms, clock.now)}</span></p>
              {#if item.stale_reason}
                <p class="dim">{item.stale_reason} · ask for it to be shown again if it matters</p>
              {/if}
              {@render checks(item)}
            </footer>
          </div>
        </details>
      </article>
    {:else}
      <article id="shown-{item.id}" class:proposal={item.proposal}>
        {@render head(item)}
        {@render body(item)}
        {@render checks(item)}
      </article>
    {/if}
  {/each}
{/snippet}

{#if split.work.length}
  <section class="shown">
    <div class="h4">
      Shown work
      <Help label="About shown work"
        >The agent's evidence that the change works: screenshots, captured output, rendered pages. The node does not check it, and it does not go to the forge.</Help
      >
    </div>
    {@render list(split.work)}
  </section>
{/if}
{#if split.proposals.length}
  <section class="shown proposals">
    <div class="h4">
      Proposals
      <Help label="About proposals"
        >Layouts or flows the agent proposes for you to choose from. They describe options rather than work done, and they do not go to the forge.</Help
      >
    </div>
    {@render list(split.proposals)}
  </section>
{/if}

<style>
  .shown {
    display: flex;
    flex-direction: column;
    gap: 9px;
  }
  article {
    min-width: 0;
    padding: 10px;
    border-radius: 4px;
    background: var(--s1);
    font-size: 12.5px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  article.folded {
    padding: 6px 10px;
  }
  article.proposal:not(.folded) {
    border-left: 3px dashed var(--ink2);
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 8px;
    flex-wrap: wrap;
  }
  .mono {
    font: 11.5px var(--mono);
    color: var(--ink2);
  }
  .dim,
  small {
    color: var(--dim);
  }
  p {
    margin: 0;
  }
  .crit {
    color: var(--crit);
  }
  .md {
    overflow-wrap: anywhere;
  }
  .md :global(p),
  .md :global(ul),
  .md :global(ol) {
    margin: 4px 0;
  }
  .md :global(pre) {
    overflow: auto;
    font: 11px/1.45 var(--mono);
  }
  /* A wide table scrolls on its own, its words whole, rather than squeezing to a letter a column. */
  .md :global(table) {
    display: block;
    max-width: 100%;
    overflow-x: auto;
    overflow-wrap: normal;
    border-collapse: collapse;
  }
  .md :global(th) {
    white-space: nowrap;
  }
  .md :global(.no-fetch) {
    color: var(--dim);
    font: 11.5px var(--mono);
  }
  .actions {
    display: flex;
    gap: 12px;
    font: 12.5px var(--sans);
  }
  iframe {
    width: 100%;
    height: 60vh;
    border: 1px solid var(--rule);
    border-radius: 4px;
    background: white;
  }
  .fold > summary {
    cursor: pointer;
    list-style: none;
    display: flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
    flex-wrap: wrap;
  }
  .fold > summary::-webkit-details-marker {
    display: none;
  }
  .fold > summary::before {
    content: '▸';
    color: var(--dim);
  }
  .fold[open] > summary::before {
    content: '▾';
  }
  .sep {
    color: var(--dim);
  }
  .fold > .body {
    margin-top: 6px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  footer {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding-top: 6px;
    border-top: 1px solid var(--rule);
  }
  .tags {
    display: flex;
    align-items: baseline;
    gap: 8px;
    flex-wrap: wrap;
  }
  .files summary {
    cursor: pointer;
    color: var(--ink2);
    font: 12px var(--sans);
  }
  ul {
    margin: 4px 0 0;
    padding-left: 18px;
  }
  code {
    overflow-wrap: anywhere;
  }
  .checks {
    font: 12px var(--sans);
    color: var(--dim);
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .checks .ok {
    color: var(--ok);
  }
  .checks .bad {
    color: var(--crit);
  }
</style>
