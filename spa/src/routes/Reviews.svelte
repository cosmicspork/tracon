<script lang="ts">
  // The review list: every review this node holds or mirrors, newest first,
  // a page at a time, in one of four views. A published row says what the
  // forge says of its change now (open, draft, merged or closed, its CI on
  // the head or on the base after a merge, comments not read yet), and
  // "needs a look" holds the ones where something happened since the
  // operator last opened them. Rows are Home's rows. What waits on the
  // operator stays on Home; this page carries no count in the navigation.
  import { Placeholder, Segmented } from '@tracon/ui/svelte'
  import LaneHeader from '../components/LaneHeader.svelte'
  import SignInBanner from '../components/SignInBanner.svelte'
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { humanizeError } from '../lib/errors'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { chipLabel } from '../lib/nodes'
  import {
    appendPage,
    ciChip,
    HISTORY_VIEWS,
    historyQuery,
    isOpen,
    repoChoices,
    repoLabel,
    rowLabel,
    rowTone,
    SECTION_INFO,
    sections,
    sourceLabel,
    type HistoryFilter,
    type HistoryView,
  } from '../lib/reviewHistory'
  import { store } from '../lib/store.svelte'
  import type { ReviewHistoryRow } from '../lib/types'
  import { publishedChange, requestName } from '../lib/verdicts'

  let view = $state<HistoryView>('all')
  let external = $state(false)
  let channel = $state('')
  let repo = $state('')
  let search = $state('')
  /** The search as asked: typing settles for a moment before it is. */
  let q = $state('')
  let rows = $state<ReviewHistoryRow[]>([])
  let next = $state<string | null>(null)
  let loading = $state(true)
  let error = $state<string | null>(null)
  /** Repositories seen in any answer, for the filter. */
  let seenRepos = $state<string[]>([])
  /** Which filter the rows shown are for, so a late answer for an old one is dropped. */
  let asked = 0

  const channels = $derived([...new Set(store.channels.map((c) => c.name))].sort())
  const repos = $derived(repoChoices(seenRepos, repo))
  const filter = $derived<HistoryFilter>({ view, external, channel, repo, q })
  const grouped = $derived(view === 'all' ? sections(rows) : [{ section: null, rows }])
  const narrowed = $derived(external || !!channel || !!repo || !!q.trim())

  $effect(() => {
    const typed = search
    const t = setTimeout(() => (q = typed), 300)
    return () => clearTimeout(t)
  })

  async function load(f: HistoryFilter, before: string | null) {
    const mine = before ? asked : ++asked
    loading = true
    error = null
    try {
      const page = await api.reviewHistory(historyQuery(f, before))
      if (mine !== asked) return
      rows = before ? appendPage(rows, page.reviews) : page.reviews
      next = page.next
      const found = page.reviews.map((r) => r.project).filter((p): p is string => !!p)
      if (found.some((p) => !seenRepos.includes(p))) seenRepos = [...new Set([...seenRepos, ...found])]
    } catch (e) {
      if (mine !== asked) return
      error = humanizeError(e instanceof Error ? e.message : String(e)) ?? 'the node did not say why'
    } finally {
      if (mine === asked) loading = false
    }
  }

  $effect(() => {
    const f = filter
    rows = []
    next = null
    void load(f, null)
  })

  function emptyLine(): string {
    if (narrowed) return 'No review matches.'
    switch (view) {
      case 'needs_look':
        return 'Nothing published needs a look: no failed CI, new comments or conflicts since you last opened each.'
      case 'open':
        return 'No review is open. New ones wait on Home.'
      case 'published':
        return 'Nothing has been published yet.'
      default:
        return 'No review yet. A session or a harness you run submits one when its work is ready.'
    }
  }

  /** The row's age: when it was decided, else submitted. */
  function ageTitle(r: ReviewHistoryRow): string {
    const at = new Date(r.at_ms).toLocaleString()
    return r.decided_ms != null ? `decided ${at}` : `submitted ${at}`
  }

  function icon(r: ReviewHistoryRow): string {
    const st = r.standing
    if (isOpen(r)) return ICON.waiting
    if (r.state === 'rejected') return ICON.cross
    if (!st) return ICON.pull_request
    if (st.needs_look.includes('ci_failed') || st.needs_look.includes('base_ci_failed')) return ICON.failed
    if (st.needs_look.includes('comments')) return ICON.report_message
    if (st.needs_look.includes('conflicts')) return ICON.warning
    if (st.state === 'merged') return ICON.merged
    if (st.state === 'closed') return ICON.closed
    return ICON.pull_request
  }
</script>

<SignInBanner />

<div class="h4">
  Reviews {#if rows.length}<b>{rows.length}{next ? '+' : ''}</b>{/if}
</div>

<div class="bar">
  <Segmented
    label="Which reviews"
    options={HISTORY_VIEWS.map((v) => ({ value: v.id, label: v.label }))}
    value={view}
    onchange={(v) => (view = v)}
  />
  <span class="filters">
    <select class="in" bind:value={channel} aria-label="Channel">
      <option value="">every channel</option>
      {#each channels as c (c)}<option value={c}>{c}</option>{/each}
    </select>
    <select class="in" bind:value={repo} aria-label="Repository">
      <option value="">every repository</option>
      {#each repos as r (r)}<option value={r}>{r}</option>{/each}
    </select>
    <input class="in find" type="search" bind:value={search} placeholder="Find by title, branch or PR number" aria-label="Find a review" />
    <label class="opt-check"><input type="checkbox" bind:checked={external} /> from a harness I ran</label>
  </span>
</div>

{#if error}
  <div class="banner crit" role="alert">
    Could not load reviews <b>· {error}</b>
    <button class="lnk" type="button" onclick={() => void load(filter, rows.length ? next : null)}>Retry</button>
  </div>
{/if}

{#if rows.length === 0 && loading}
  <Placeholder what="reviews" />
{:else if rows.length === 0 && !error}
  <div class="empty">{emptyLine()}</div>
{:else}
  {#each grouped as g (g.section ?? 'rows')}
    <section>
      {#if g.section}
        <LaneHeader heading={SECTION_INFO[g.section].heading} count={g.rows.length} hint={SECTION_INFO[g.section].hint} />
      {/if}
      <div class="rows">
        {#each g.rows as r (r.id)}
          {@const change = publishedChange(r.publish_result)}
          {@const ci = ciChip(r.standing, r.base)}
          {@const st = r.standing}
          {@const stale = !r.held_here && r.reachable === false}
          <div class="line qrow gutter tone-{rowTone(r)}" class:stale>
            <a class="row" href="/reviews/{r.id}">
              <span class="age" title={ageTitle(r)}>{formatAge(r.at_ms, clock.now)}</span>
              <span class="gi" aria-hidden="true">{icon(r)}</span>
              <span class="body">
                <span class="ti"><em>{rowLabel(r)}</em>{r.title}</span>
                <span class="qrow-meta">
                  <span class="chip" class:off={stale} title={r.held_here ? 'held by this node' : stale ? 'shown as last mirrored' : 'mirrored from the node that holds it'}
                    >{chipLabel(store.nodes, r.node_id)}{#if stale && r.mirrored_ms} · last seen {formatAge(r.mirrored_ms, clock.now)}{/if}</span
                  >
                  <span><span class="i">{ICON.repo}</span><code>{repoLabel(r)}</code></span>
                  {#if r.branch}<span><span class="i">{ICON.branch}</span><code>{r.branch}</code></span>{/if}
                  {#if ci}<span class="chip solid {ci.tone === 'wait' ? '' : ci.tone}"
                      ><span aria-hidden="true">{ci.tone === 'crit' ? ICON.failed : ci.tone === 'ok' ? ICON.passed : ICON.ring_or_spinner}</span>{ci.label}</span
                    >{/if}
                  {#if st?.draft && st.state === 'open' && st.needs_look.length}<span>draft</span>{/if}
                  {#if st && st.unread > 0 && !st.needs_look.includes('comments')}<span>{st.unread} unread</span>{/if}
                  {#if st && st.follow_ups > 0}<span>{st.follow_ups === 1 ? '1 follow-up' : `${st.follow_ups} follow-ups`}</span>{/if}
                  {#if st?.ci_on === 'base' && st.ci === 'failed'}<span>nothing follows up after a merge</span>{/if}
                  <span>{sourceLabel(r)}</span>
                  {#if r.session_id}<span><span class="i">{ICON.node_tool}</span>{r.channel}</span>{/if}
                </span>
              </span>
            </a>
            <span class="side">
              {#if change}
                <a class="pr" href={change.url} target="_blank" rel="noopener noreferrer">{requestName(r.publish_result) ?? 'published'}</a>
              {/if}
            </span>
          </div>
        {/each}
      </div>
    </section>
  {/each}
  {#if next}
    <button class="btn more" type="button" disabled={loading} onclick={() => void load(filter, next)}
      >{loading ? 'Loading…' : 'Load more'}</button
    >
  {/if}
{/if}

<style>
  .bar {
    display: flex;
    flex-wrap: wrap;
    gap: 10px 16px;
    align-items: center;
    margin-bottom: 16px;
  }
  .filters {
    margin-left: auto;
    display: flex;
    flex-wrap: wrap;
    gap: 8px 10px;
    align-items: center;
    font: 12.5px var(--sans);
  }
  .find {
    min-width: 220px;
  }
  .opt-check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--ink2);
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-width: 0;
    margin-bottom: 18px;
  }
  .rows {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  /* The link covers the gutter and the title; the change's link is the
     row's last column, as SessionRow's spend is. */
  .line {
    grid-template-columns: minmax(0, 1fr) auto;
    padding: 0;
  }
  .row {
    display: grid;
    grid-template-columns: 52px 22px minmax(0, 1fr);
    column-gap: 10px;
    align-items: start;
    padding: 10px 0 10px 14px;
    color: inherit;
    text-decoration: none;
    min-width: 0;
  }
  .row:hover .ti {
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .row > .age {
    font: 12px var(--mono);
    color: var(--dim);
    padding-top: 2px;
    white-space: nowrap;
  }
  .row > .gi {
    font: 14px/20px var(--mono);
    text-align: center;
  }
  .tone-wait .gi,
  .tone-wait .ti em {
    color: var(--wait);
  }
  .tone-run .gi,
  .tone-run .ti em {
    color: var(--acc);
  }
  .tone-ok .gi,
  .tone-ok .ti em {
    color: var(--ok);
  }
  .tone-crit .gi,
  .tone-crit .ti em {
    color: var(--crit);
  }
  .tone-dim .gi {
    color: var(--dim);
  }
  .body {
    min-width: 0;
    display: block;
  }
  .ti {
    display: block;
  }
  .side {
    padding: 0 14px 0 10px;
  }
  .pr {
    font: 12px var(--mono);
    color: var(--ink2);
  }
  /* Its node has not been heard from: the row is as last mirrored, dimmed. */
  .line.stale {
    --tone: var(--dim);
    --tone-wash: transparent;
    opacity: 0.7;
  }
  .line.stale .gi,
  .line.stale .ti em {
    color: var(--dim);
  }
  .more {
    margin-top: 4px;
    align-self: flex-start;
  }
  @media (max-width: 700px) {
    .filters {
      margin-left: 0;
      width: 100%;
    }
    .filters select,
    .find {
      flex: 1 1 140px;
      min-width: 0;
    }
    .line {
      grid-template-columns: minmax(0, 1fr);
    }
    .row {
      grid-template-columns: 40px 18px minmax(0, 1fr);
      padding: 10px 10px 0;
    }
    .side {
      grid-column: 1;
      padding: 6px 10px 10px 78px;
      margin-top: 0;
    }
  }
</style>
