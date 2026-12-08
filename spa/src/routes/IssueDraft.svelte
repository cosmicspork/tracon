<script lang="ts">
  // An issue draft's own page: everything the queue's row leaves out. The
  // body rendered (or as source), its attachments, the exact text
  // publication sends, and the decision: publish, discard with a reason, or,
  // for a publication whose outcome is unknown, reconcile.
  import { api, ApiError } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { renderMessage } from '../lib/markdown'
  import { cannotReach, HELD_TITLE, nodeLabel } from '../lib/nodes'
  import { router } from '../lib/router.svelte'
  import { store } from '../lib/store.svelte'
  import { attachments, draftMarker, ISSUE_REPO, outgoingBody } from '../lib/issue-draft'
  import { leaveAfterVerdict } from '../lib/verdict-nav'
  import Name from '../components/Name.svelte'
  import type { OperatorIssue } from '../lib/types'

  let { id }: { id: string } = $props()

  let issue = $state<OperatorIssue | null>(null)
  let loaded = $state(false)
  let missing = $state(false)
  let error = $state<string | null>(null)
  let busy = $state(false)
  let source = $state(false)
  let reason = $state('')
  /** The route this draft was opened from; a decision goes back to it. */
  let openedFrom: string | null = null

  /** The peer that holds it, as the queue read it: its page is read and
      decided there. */
  function owner(): string {
    return store.issues.find((i) => i.id === id)?.held_by ?? ''
  }

  async function load() {
    const node = owner()
    try {
      const read = await api.operatorIssue(id, node)
      issue = node ? { ...read, held_by: node } : read
      error = null
      missing = false
    } catch (e) {
      missing = e instanceof ApiError && e.status === 404
      error = e instanceof Error ? e.message : String(e)
    } finally {
      loaded = true
    }
  }

  $effect(() => {
    void id
    openedFrom = router.previous
    loaded = false
    issue = null
    void load()
  })

  const held = $derived(issue ? cannotReach(store.nodes, store.mesh, issue.held_by) : null)
  const files = $derived(issue ? attachments(issue) : [])
  const open = $derived(issue?.state === 'draft' || issue?.state === 'uncertain')

  function leave() {
    void store.refetch()
    leaveAfterVerdict(router, { prefix: '/issue-drafts', id, from: openedFrom, fallback: '/' })
  }

  async function act(what: () => Promise<unknown>) {
    if (busy) return
    busy = true
    error = null
    try {
      await what()
      leave()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
      await load()
    } finally {
      busy = false
    }
  }

  const node = () => issue?.held_by ?? ''
  const publish = () => act(() => api.publishOperatorIssue(id, node()))
  const discard = () => act(() => api.discardOperatorIssue(id, reason.trim(), node()))
  const reconcile = () => act(() => api.reconcileOperatorIssue(id, node()))
</script>

{#if !loaded}
  <div class="empty">Loading issue draft…</div>
{:else if !issue && missing}
  <div class="banner crit">not found <b>· {error ?? 'no such issue draft'}</b></div>
{:else if !issue}
  <div class="banner crit" role="alert">
    Could not load this issue draft <b>· {error}</b>
    <button class="lnk" onclick={load}>Retry</button>
  </div>
{:else}
  <div class="page">
    <div class="head" class:done={!open}>
      <span class="bar"></span>
      <span class="mono">{formatAge(issue.created_ms, clock.now)}</span>
      <span class="t">
        <em>Issue draft</em>
        {issue.title}
        <small>{issue.state}{#if issue.held_by} · on {nodeLabel(store.nodes, issue.held_by)}{/if}</small>
      </span>
    </div>

    <dl class="kv">
      <dt>Asked by</dt>
      <dd class="m">
        {#if issue.session_id}<Name kind="session" id={issue.session_id} href="/sessions/{issue.session_id}" />{:else}an external agent on {issue.channel}{/if}
      </dd>
      <dt>Node</dt>
      <dd class="m">{nodeLabel(store.nodes, issue.held_by || issue.node_id || store.node?.id || '')}</dd>
      <dt>Publishes to</dt>
      <dd class="m">{ISSUE_REPO}</dd>
      <dt>Marker</dt>
      <dd class="m"><code>{draftMarker(issue)}</code></dd>
      {#if issue.published_url}
        <dt>Published</dt>
        <dd class="m"><a href={issue.published_url} target="_blank" rel="noreferrer">{ISSUE_REPO}{#if issue.published_number}#{issue.published_number}{/if}</a></dd>
      {/if}
      {#if issue.state === 'discarded'}
        <dt>Discarded</dt>
        <dd class="m">{issue.discard_reason || 'no reason given'}</dd>
      {/if}
    </dl>

    <section class="doc">
      <div class="dochead">
        <span>Body</span>
        <button class="lnk" type="button" onclick={() => (source = !source)}>{source ? 'Rendered' : 'Source'}</button>
      </div>
      {#if source}
        <pre class="src">{issue.body}</pre>
      {:else}
        <article class="md">{@html renderMessage(issue.body)}</article>
      {/if}
    </section>

    {#each files as file, i (i)}
      <section class="doc">
        <div class="dochead"><span>Attachment · {file.name}</span></div>
        <pre class="src">{file.content}</pre>
      </section>
    {/each}

    <details class="doc outgoing">
      <summary class="dochead">Exact outgoing body</summary>
      <pre class="src">{outgoingBody(issue)}</pre>
    </details>

    {#if issue.publish_error}<p class="bad" role="alert">Last publication failed: {issue.publish_error}</p>{/if}
    {#if held}<p class="why" title={HELD_TITLE}>{held}</p>{/if}
    {#if error}<p class="bad" role="alert">{error}</p>{/if}

    {#if issue.state === 'draft'}
      <div class="decide">
        <button class="btn p" onclick={publish} disabled={busy || held !== null}>Publish to {ISSUE_REPO}</button>
        <input bind:value={reason} placeholder="Reason for the agent (optional)" aria-label="Discard reason" maxlength="2000" disabled={busy || held !== null} />
        <button class="btn d" onclick={discard} disabled={busy || held !== null}>Discard</button>
      </div>
    {:else if issue.state === 'uncertain'}
      <div class="decide">
        <p class="note">Publication may or may not have reached {ISSUE_REPO}. Search its issues for the marker above before retrying.</p>
        <button class="btn p" onclick={reconcile} disabled={busy || held !== null}>I searched and the marker is absent · retry</button>
        <input bind:value={reason} placeholder="Reason for the agent (optional)" aria-label="Discard reason" maxlength="2000" disabled={busy || held !== null} />
        <button class="btn d" onclick={discard} disabled={busy || held !== null}>Discard</button>
      </div>
    {:else if issue.state === 'publishing'}
      <p class="note">Publishing to {ISSUE_REPO}…</p>
    {/if}
  </div>
{/if}

<style>
  .page { display: grid; gap: 14px; min-width: 0; }
  .head {
    display: grid;
    grid-template-columns: 3px 72px minmax(0, 1fr);
    gap: 0 14px;
    align-items: center;
    background: linear-gradient(90deg, var(--wash-wait), var(--s1) 42%);
    border-radius: 4px;
    padding: 10px 14px 10px 0;
    overflow: hidden;
  }
  .head .bar { align-self: stretch; background: var(--wait); border-radius: 2px 0 0 2px; }
  .head.done { background: linear-gradient(90deg, var(--wash-dim), var(--s1) 42%); }
  .head.done .bar { background: var(--dim); }
  .mono { font: 12px var(--mono); color: var(--dim); }
  .t { font-weight: 500; min-width: 0; overflow-wrap: anywhere; }
  .t em { font-style: normal; font-weight: 400; color: var(--wait); }
  .head.done .t em { color: var(--dim); }
  .t small { display: block; font: 12px var(--mono); color: var(--dim); margin-top: 2px; }
  .kv { display: grid; grid-template-columns: max-content 1fr; gap: 5px 16px; font-size: 13.5px; margin: 0; }
  .kv dt { font: 11px var(--mono); letter-spacing: 0.08em; text-transform: uppercase; color: var(--dim); padding-top: 3px; }
  .kv dd { margin: 0; min-width: 0; overflow-wrap: anywhere; }
  .kv dd.m { font: 12.5px var(--mono); color: var(--ink2); }
  .doc { background: var(--s1); border-radius: 4px; padding: 10px 14px 4px; min-width: 0; }
  .dochead {
    display: flex; justify-content: space-between; align-items: baseline; gap: 10px;
    font: 11px var(--mono); letter-spacing: 0.08em; text-transform: uppercase; color: var(--dim); margin-bottom: 6px;
  }
  .dochead .lnk { text-transform: none; letter-spacing: 0; font-size: 12px; }
  summary.dochead { cursor: pointer; display: list-item; padding-bottom: 6px; }
  .src { margin: 0 0 10px; white-space: pre-wrap; overflow-wrap: anywhere; font: 12px/1.5 var(--mono); color: var(--ink); }
  .md { max-width: 72ch; line-height: 1.55; color: var(--ink); overflow-wrap: anywhere; padding-bottom: 8px; }
  .md :global(h1), .md :global(h2), .md :global(h3), .md :global(h4) { margin: .8em 0 .3em; font: 600 1em var(--sans); }
  .md :global(:first-child) { margin-top: 0; }
  .md :global(code) { background: var(--s2); border-radius: 3px; padding: 0 3px; font: 12.5px var(--mono); }
  .md :global(pre) { background: var(--s2); border-radius: 4px; padding: 8px 10px; overflow-x: auto; }
  .md :global(pre code) { background: none; padding: 0; }
  .md :global(a) { color: var(--acc); }
  .decide { display: flex; gap: 10px; flex-wrap: wrap; align-items: center; border-top: 1px solid var(--rule); padding-top: 14px; }
  .decide input { flex: 1; min-width: 200px; width: auto; font-size: 13px; }
  .decide .note { flex-basis: 100%; }
  .note { margin: 0; color: var(--ink2); font-size: 13px; }
  .bad { margin: 0; color: var(--crit); font-size: 13px; }
  .why { margin: 0; color: var(--dim); font: 11.5px var(--mono); }
  @media (max-width: 700px) {
    .head { grid-template-columns: 3px auto minmax(0, 1fr); gap: 0 10px; padding-right: 10px; }
    .kv { grid-template-columns: minmax(0, 1fr); gap: 2px 0; }
    .kv dd { margin-bottom: 6px; }
    .decide { position: sticky; bottom: var(--tabbar, 0px); z-index: 5; background: var(--bg); padding: 10px 0; gap: 8px; }
    .decide input { order: -1; flex-basis: 100%; min-width: 0; }
    .decide .btn { flex: 1 1 auto; padding-inline: 10px; }
  }
</style>
