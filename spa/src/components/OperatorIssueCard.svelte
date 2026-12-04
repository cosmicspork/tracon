<script lang="ts">
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { renderMessage } from '../lib/markdown'
  import type { OperatorIssue } from '../lib/types'
  import { cannotReach, nodeLabel } from '../lib/nodes'
  import { store } from '../lib/store.svelte'
  let { issue, done }: { issue: OperatorIssue; done?: () => void } = $props()
  let busy = $state(false)
  // A peer's draft is decided on that peer, so only while it can be reached.
  const held = $derived(cannotReach(store.nodes, store.mesh, issue.held_by))
  let error = $state<string | null>(null)
  const attachments = $derived.by(() => { try { return JSON.parse(issue.attachments_json) as { name: string; content: string }[] } catch { return [] } })
  const outgoingBody = $derived(`${issue.body}\n\n## Inspectable attachments\n\n\`\`\`json\n${JSON.stringify(attachments, null, 2)}\n\`\`\`\n\n<!-- tracon-issue-draft:${issue.id} -->`)
  async function publish() {
    if (busy || issue.state !== 'draft') return
    busy = true; error = null
    try { await api.publishOperatorIssue(issue.id, issue.held_by ?? ''); done?.() }
    catch (e) { error = e instanceof Error ? e.message : String(e) }
    finally { busy = false }
  }
  let discarding = $state(false)
  let discardReason = $state('')
  async function discard() {
    if (busy || (issue.state !== 'draft' && issue.state !== 'uncertain')) return
    busy = true; error = null
    try { await api.discardOperatorIssue(issue.id, discardReason, issue.held_by ?? ''); discarding = false; done?.() }
    catch (e) { error = e instanceof Error ? e.message : String(e) }
    finally { busy = false }
  }
  async function reconcile() {
    if (busy || issue.state !== 'uncertain') return
    busy = true; error = null
    try { await api.reconcileOperatorIssue(issue.id, issue.held_by ?? ''); done?.() }
    catch (e) { error = e instanceof Error ? e.message : String(e) }
    finally { busy = false }
  }
</script>
<article class="card">
  <span class="age">{formatAge(issue.created_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{ICON.forge}</span>
  <div class="col">
  <div class="label"><em>Issue draft</em> · {issue.state}{#if issue.held_by}{' · on '}{nodeLabel(store.nodes, issue.held_by)}{/if}{#if issue.session_id}{' · '}<a href="/sessions/{issue.session_id}">session</a>{/if}</div>
  <h3>{issue.title}</h3>
  <details><summary>Exact outgoing issue body</summary><pre>{outgoingBody}</pre></details>
  <!-- The agent's Markdown, read as prose; the section above keeps the literal text publication sends. -->
  <div class="body md">{@html renderMessage(issue.body)}</div>
  {#if attachments.length}<details><summary>{attachments.length} inspectable attachment{attachments.length === 1 ? '' : 's'}</summary>{#each attachments as attachment}<h4>{attachment.name}</h4><pre>{attachment.content}</pre>{/each}</details>{/if}
  {#if issue.published_url}<a href={issue.published_url} target="_blank" rel="noreferrer">Published issue{#if issue.published_number} #{issue.published_number}{/if}</a>{:else if issue.state === 'draft'}<button class="btn p" onclick={publish} disabled={busy || held !== null}>Authorize publication to cosmicspork/tracon</button>{:else if issue.state === 'uncertain'}<button class="btn" onclick={reconcile} disabled={busy || held !== null}>I confirmed the draft marker is absent; retry</button>{/if}
  {#if issue.state === 'discarded'}<div class="label">Discarded{#if issue.discard_reason}: {issue.discard_reason}{/if}</div>{:else if issue.state === 'draft' || issue.state === 'uncertain'}
    {#if discarding}<form class="discard" onsubmit={(e) => { e.preventDefault(); discard() }}><input bind:value={discardReason} placeholder="Reason for the agent (optional)" aria-label="Discard reason" maxlength="2000" /><button class="btn d" type="submit" disabled={busy || held !== null}>Discard draft</button><button class="lnk" type="button" onclick={() => (discarding = false)} disabled={busy}>Keep</button></form>
    {:else}<button class="lnk d secondary" onclick={() => (discarding = true)} disabled={busy || held !== null}>Discard…</button>{/if}
  {/if}
  {#if held}<div class="why">{held}</div>{/if}
  {#if issue.publish_error}<div class="error">Last publication failed: {issue.publish_error}</div>{/if}
  {#if error}<div class="error">{error}</div>{/if}
  </div>
</article>
<style>
  /* Waiting on you, like the rows beside it: the amber bar and wash. */
  .card {
    background: linear-gradient(90deg, var(--wash-wait), transparent 38%), var(--s1);
    box-shadow: inset 3px 0 0 var(--wait);
    border-radius: 0 6px 6px 0;
    padding: 10px 14px;
    display: grid;
    grid-template-columns: 52px 22px minmax(0, 1fr);
    column-gap: 10px;
    align-items: start;
  }
  /* The transcript's gutter: age, then the icon, then the card. */
  .age { font: 12px var(--mono); color: var(--dim); padding-top: 2px; white-space: nowrap; }
  .gi { font: 14px/20px var(--mono); text-align: center; color: var(--wait); }
  @media (max-width: 700px) {
    .card { grid-template-columns: 40px 18px minmax(0, 1fr); padding: 10px; }
  }
  .col {
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 4px;
  }
  .col > * { max-width: 100%; }
  .label { font: 12px var(--mono); color: var(--dim); }
  .label em { font: 500 14px var(--sans); font-style: normal; color: var(--wait); }
  h3 { margin: .2rem 0; font: 600 15px var(--sans); overflow-wrap: anywhere; }
  details { align-self: stretch; }
  summary { cursor: pointer; font: 12px var(--mono); color: var(--ink2); }
  h4 { margin: .4rem 0 .2rem; font: 12px var(--mono); color: var(--ink2); }
  pre { align-self: stretch; margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; background: var(--s2); color: var(--ink); padding: 8px; border-radius: 3px; font: 12.5px/1.45 var(--mono); }
  .body { align-self: stretch; overflow-wrap: anywhere; }
  .md > :global(:first-child) { margin-top: 0; }
  .md > :global(:last-child) { margin-bottom: 0; }
  .md :global(p), .md :global(ul), .md :global(ol), .md :global(pre), .md :global(blockquote), .md :global(table) { margin: 4px 0; }
  .md :global(ul), .md :global(ol) { padding-left: 2.5ch; }
  .md :global(h1), .md :global(h2), .md :global(h3), .md :global(h4) { margin: .7em 0 .2em; font: 600 1em var(--sans); }
  .md :global(code) { background: var(--s2); border-radius: 3px; padding: 0 3px; font: 12.5px var(--mono); }
  .md :global(pre) { background: var(--s2); border-radius: 4px; padding: 8px 10px; overflow-x: auto; white-space: pre; }
  .md :global(pre code) { background: none; padding: 0; overflow-wrap: normal; }
  .md :global(table) { display: block; max-width: 100%; overflow-x: auto; border-collapse: collapse; }
  .md :global(th), .md :global(td) { border: 1px solid var(--rule); padding: 2px 8px; text-align: left; }
  .md :global(blockquote) { border-left: 2px solid var(--rule); padding-left: 1.5ch; color: var(--ink2); }
  .md :global(a) { color: var(--acc); }
  .md :global(.no-fetch) { color: var(--dim); }
  .error { color: var(--crit); margin-top: .4rem; font-size: 12.5px; }
  /* Why a control is off: its node cannot be reached. */
  .why { color: var(--dim); margin-top: .4rem; font: 11.5px var(--mono); }
  .discard { align-self: stretch; display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; margin-top: .4rem; }
  .discard input { flex: 1 1 12rem; min-width: 0; background: var(--s2); color: var(--ink); border: 1px solid transparent; border-radius: 4px; padding: 6px 9px; }
  .secondary { margin-top: .2rem; }
</style>
