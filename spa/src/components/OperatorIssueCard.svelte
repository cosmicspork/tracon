<script lang="ts">
  // An issue draft in Home's queue: one row, like every request beside it.
  // The body, its attachments and the exact outgoing text are read on the
  // draft's own page; the row says where it goes and how long it is.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { draftHref, draftSummary } from '../lib/issue-draft'
  import type { OperatorIssue } from '../lib/types'
  import { cannotReach, HELD_TITLE, nodeLabel, STALE_TITLE, staleReason } from '../lib/nodes'
  import { store } from '../lib/store.svelte'
  let { issue, done }: { issue: OperatorIssue; done?: () => void } = $props()
  let busy = $state(false)
  let error = $state<string | null>(null)
  // A peer's draft is decided on that peer, so only while it can be reached.
  const held = $derived(cannotReach(store.nodes, store.mesh, issue.held_by))
  const waiting = $derived(issue.state === 'draft' || issue.state === 'uncertain')
  // Its node's frames reach this one minutes late: it may be decided there.
  const stale = $derived(held === null ? staleReason(store.nodes, issue.held_by) : null)
  const tone = $derived(held !== null || !waiting || stale !== null ? 'tone-dim' : 'tone-wait')
  const summary = $derived(draftSummary(issue))

  async function publish() {
    if (busy || issue.state !== 'draft') return
    busy = true; error = null
    try { await api.publishOperatorIssue(issue.id, issue.held_by ?? ''); done?.() }
    catch (e) { error = e instanceof Error ? e.message : String(e) }
    finally { busy = false }
  }
  async function discard() {
    if (busy || issue.state !== 'draft') return
    busy = true; error = null
    try { await api.discardOperatorIssue(issue.id, '', issue.held_by ?? ''); done?.() }
    catch (e) { error = e instanceof Error ? e.message : String(e) }
    finally { busy = false }
  }
</script>

<article class="qrow gutter {tone}" data-testid="issue-draft-row">
  <span class="age">{formatAge(issue.created_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{ICON.forge}</span>
  <span class="main">
    <span class="ti"><em>Issue draft</em><a class="title" href={draftHref(issue)}>{issue.title}</a></span>
    <span class="qrow-meta"
      >{#each summary as part}<span>{part}</span>{/each}{#if issue.state !== 'draft'}<span class="state">{issue.state === 'uncertain' ? 'publication uncertain · open it to reconcile' : issue.state}</span>{/if}{#if issue.held_by}<span
          ><span class="i">{ICON.runner}</span>{nodeLabel(store.nodes, issue.held_by)}</span
        >{/if}{#if issue.session_id}<a href="/sessions/{issue.session_id}">session</a>{/if}</span
    >
    {#if stale}<span class="stale" title={STALE_TITLE}>{stale}</span>{/if}
    {#if issue.publish_error}<span class="err">Last publication failed: {issue.publish_error}</span>{/if}
    {#if error}<span class="err" role="alert">{error}</span>{/if}
  </span>
  <span class="side">
    <a class="lnk" href={draftHref(issue)} title="Read the body, its attachments and the exact text publication sends">Open</a>
    {#if held !== null}
      <span class="why" title={HELD_TITLE}>{held}</span>
    {:else if issue.state === 'draft'}
      <button class="lnk d" disabled={busy} onclick={discard} title="Discard without a reason; open it to give the agent one">Discard</button>
      <button class="btn p" disabled={busy} onclick={publish}>Publish</button>
    {:else if issue.published_url}
      <a class="lnk" href={issue.published_url} target="_blank" rel="noreferrer">#{issue.published_number ?? 'issue'}</a>
    {/if}
  </span>
</article>

<style>
  .main {
    display: block;
    min-width: 0;
  }
  .ti {
    display: block;
  }
  .title {
    color: inherit;
    text-decoration: none;
    font-weight: 500;
  }
  .title:hover {
    text-decoration: underline;
  }
  .stale {
    display: block;
    color: var(--ink2);
    font-size: 12.5px;
    margin-top: 3px;
  }
  .err {
    display: block;
    color: var(--crit);
    font-size: 12.5px;
    margin-top: 3px;
  }
  .why {
    font: 11.5px var(--mono);
    color: var(--dim);
    white-space: normal;
  }
</style>
