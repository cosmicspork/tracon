<script lang="ts">
  // One row of everything a session or a task is linked to: Task · Plan doc ·
  // Sessions · Review · pull or merge request · Branch, the page it is on not
  // linked to itself. Read from the node's links route, recorded state only.
  // `links` is bound so the page can choose its actions from the same read.
  import { api } from '../lib/api'
  import { ICON } from '../lib/icons'
  import { workLinks } from '../lib/workLinks'
  import type { WorkLinks } from '../lib/types'
  import Name from './Name.svelte'

  let {
    itemId = null,
    sessionId = null,
    stamp = '',
    links = $bindable(null),
  }: {
    itemId?: string | null
    sessionId?: string | null
    /** Read the links again when this changes: the session's state, say. */
    stamp?: string
    links?: WorkLinks | null
  } = $props()

  let error = $state<string | null>(null)

  async function load() {
    try {
      links = itemId ? await api.workLinks(itemId) : sessionId ? await api.sessionLinks(sessionId) : null
      error = null
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    }
  }
  $effect(() => {
    void itemId
    void sessionId
    void stamp
    void load()
  })
  const groups = $derived(links ? workLinks(links, { itemId, sessionId }) : [])

  /** A link chip's glyph: what it leads to. */
  function linkIcon(group: string | null, l: { text: string; external?: boolean }): string {
    if (group === 'Sessions') return ICON.execute
    if (group === 'Branch') return ICON.branch
    if (l.text === 'Task') return ICON.plan_update
    if (l.text === 'Plan doc') return ICON.read
    if (l.text === 'Review') return ICON.pull_request
    if (l.external) return ICON.merged
    return ICON.read
  }
</script>

{#if groups.length}
  <nav class="links" aria-label="Linked to this work" data-testid="work-links">
    {#each groups as g, i (i)}
      {#each g.links as l, j (j)}
        <span class="chip solid">
          <span class="i" aria-hidden="true">{linkIcon(g.label, l)}</span>
          {#if !l.href}<span class="m" title={l.title}>{l.text}</span>
          {:else if l.here}<b title={l.id ? `${l.title ?? ''} · ${l.id}` : l.title}>{l.text}</b>
          {:else if l.id}<Name id={l.id} kind={l.kind} label={l.text} href={l.href} hint={l.title} />
          {:else if l.external}<a href={l.href} title={l.title} target="_blank" rel="noopener">{l.text}</a>
          {:else}<a href={l.href} title={l.title}>{l.text}</a>{/if}
          {#if l.note}<span class="st">{l.note}</span>{/if}
        </span>
      {/each}
    {/each}
  </nav>
{:else if error}
  <div class="banner dim">links unavailable <b>· {error}</b></div>
{/if}

<style>
  .links {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    min-width: 0;
    margin: 10px 0;
  }
  .links .chip {
    font-size: 11.5px;
    padding: 2px 7px;
    gap: 5px;
    overflow-wrap: anywhere;
    max-width: 100%;
    min-width: 0;
    /* A solid chip keeps to one line; a branch longer than the screen wraps. */
    white-space: normal;
  }
  /* :global so a Name's own link (a task, a session) reads as its siblings do. */
  .links .chip :global(a) {
    color: var(--ink);
    text-decoration: none;
  }
  .links .chip :global(a:hover) {
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .links .chip b {
    font-weight: 600;
    color: var(--ink);
  }
  .links .chip .i {
    color: var(--dim);
  }
  .st,
  .m {
    color: var(--dim);
    font: 12px var(--mono);
    overflow-wrap: anywhere;
  }
</style>
