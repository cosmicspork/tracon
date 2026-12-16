<script lang="ts">
  import HtmlImport from '../components/HtmlImport.svelte'
  import { Banner, Empty, LoadGate, SectionHeader } from '@tracon/ui/svelte'
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { defaultChannel, rememberChannel, rememberedChannel } from '../lib/channel'
  import { hasAnswer } from '../lib/load'
  import { Loader } from '../lib/loader.svelte'
  import { docIcon, groupDocs, kindLabel, kindOf } from '../lib/docs'
  import { ICON } from '../lib/icons'
  import { router } from '../lib/router.svelte'
  import { store } from '../lib/store.svelte'
  import type { DocKindInfo, Document, RecallHit } from '../lib/types'

  let channel = $state<string>('')
  const listing = new Loader<Document[]>()
  let query = $state('')
  let hits = $state<RecallHit[] | null>(null)
  let creating = $state(false)
  let importing = $state(false)
  let newSlug = $state('')
  let showArchived = $state(false)
  let kindFilter = $state('')
  // The node's kinds, the one list grouping, the kind filter and the slug
  // hint follow. Until it answers the list is shown ungrouped by order.
  let kinds = $state<DocKindInfo[]>([])
  $effect(() => {
    void store.docsVersion
    api
      .docKinds()
      .then((k) => (kinds = k.kinds))
      .catch(() => {})
  })
  // What a new document may be called: the configured kinds and the plan. An
  // imported file's name is kept as its slug only under one of these, so a
  // file named `shown-…` or `context-…` is suggested as `ref-…`.
  const writable = $derived(kinds.filter((k) => !k.reserved || k.kind === 'plan').map((k) => k.kind))

  const channels = $derived(store.channels.map((c) => c.name))

  $effect(() => {
    if (!channel && channels.length)
      channel = defaultChannel({
        names: store.channels.filter((c) => !c.archived).map((c) => c.name),
        remembered: rememberedChannel(),
        nodeDefault: store.node?.default_channel,
      }) || channels[0]
  })

  $effect(() => {
    void store.docsVersion
    // Wait for the channel list: listing every channel first and then the
    // chosen one shows the wrong documents for a moment.
    if (!store.loads.channels.loaded || (!channel && channels.length)) return
    const name = channel || undefined
    const archived = showArchived
    const kind = kindFilter || undefined
    listing.load(`${name ?? ''}|${archived}|${kind ?? ''}`, () => api.docs(name, kind, archived).then((d) => d.docs))
  })
  // Before the channel list answers there is nothing to ask for yet.
  const status = $derived(store.loads.channels.loaded ? listing : store.loads.channels)
  const shown = $derived(hasAnswer(status))
  const retry = () => (store.loads.channels.loaded ? listing.retry() : void store.refetch())
  const docs = $derived(listing.value ?? [])

  // This node embeds, but could not reach its endpoint for this query: the
  // results are narrower than usual, and a search that quietly got worse is
  // exactly what nobody notices.
  let textOnly = $state(false)
  let searchTimer: ReturnType<typeof setTimeout> | undefined
  $effect(() => {
    const q = query.trim()
    const kind = kindFilter || undefined
    clearTimeout(searchTimer)
    if (!q) {
      hits = null
      textOnly = false
      return
    }
    searchTimer = setTimeout(() => {
      api
        .searchDocs(q, channel || undefined, kind)
        .then((d) => {
          hits = d.hits
          textOnly = d.text_only ?? false
        })
        .catch(() => (hits = []))
    }, 150)
  })

  const live = $derived(docs.filter((d) => !d.archived))
  const grouped = $derived(groupDocs(docs, kinds))
  // Archived documents close the list in their own section, folded until
  // asked for: the closed list does not fetch them.
  const liveGroups = $derived(grouped.filter(([kind]) => kind !== 'archived'))
  const archivedDocs = $derived(grouped.find(([kind]) => kind === 'archived')?.[1] ?? [])
  const hint = (kind: string) => kinds.find((k) => k.kind === kind)?.description ?? ''
  const label = (kind: string) => kindLabel(kind, kinds).toLowerCase()

  function openNew() {
    creating = !creating
    importing = false
  }
  function openImport() {
    importing = !importing
    creating = false
  }

  function create() {
    const slug = newSlug.trim().toLowerCase()
    if (!slug || !channel) return
    router.go(`/docs/${channel}/${slug}/edit`)
  }

  function imported(document: Document) {
    importing = false
    router.go(`/docs/${document.channel}/${document.slug}`)
  }
</script>

<div class="page">
  <div class="phead">
    <h1 class="h4">
      Documents
      <b
        >{shown ? `${live.length} on ` : 'on '}{channel || '…'}{store.mesh?.hub.state === 'unreachable'
          ? ' · hub down · search is local'
          : ''}</b
      >
    </h1>
    <span class="grow"></span>
    <button class="btn" type="button" aria-expanded={importing} onclick={openImport}>Import HTML</button>
    <button class="btn p" type="button" aria-expanded={creating} onclick={openNew}>New Markdown</button>
  </div>

  <div class="toolbar">
    {#if channels.length > 1}
      <label class="pick"><span aria-hidden="true">{ICON.node_tool}</span>
        <select class="select" aria-label="Channel" bind:value={channel} onchange={() => rememberChannel(channel)}>
          {#each channels as c (c)}<option value={c}>{c}</option>{/each}
        </select>
      </label>
    {/if}
    {#if kinds.length}
      <label class="pick"><span aria-hidden="true">{ICON.plan_update}</span>
        <select class="select" aria-label="Kind" bind:value={kindFilter}>
          <option value="">every kind</option>
          {#each kinds as k (k.kind)}<option value={k.kind} title={k.description}>{k.label}</option>{/each}
        </select>
      </label>
    {/if}
    <input class="input grow search" placeholder="Search by content" aria-label="Search documents" bind:value={query} />
  </div>

  {#if creating}
    <div class="card on-s1">
      <div class="chead"><b>New Markdown</b><span class="scope">on {channel || '…'}</span><span class="acts"><button class="lnk" type="button" onclick={() => (creating = false)}>Cancel</button></span></div>
      <form class="slugform" onsubmit={(event) => { event.preventDefault(); create() }}>
        <label class="field"><span>Slug</span><input class="input mono" placeholder="kind-slug, e.g. guide-deploy" bind:value={newSlug} /></label>
        <button class="btn" type="submit" disabled={!newSlug.trim()}>Write Markdown</button>
        {#if writable.length}<small class="kinds">Kinds: {writable.join(', ')}.</small>{/if}
      </form>
    </div>
  {/if}

  {#if importing}
    <HtmlImport {channel} kinds={writable} onimported={imported} oncancel={() => (importing = false)} />
  {/if}

  {#if hits !== null}
    <section class="lane hits">
      <SectionHeader variant="pill" detail={hits.length} hint={`for "${query.trim()}", best first`}>
        matches
        {#snippet aside()}<button class="lnk" type="button" onclick={() => (query = '')}>clear</button>{/snippet}
      </SectionHeader>
      {#if textOnly}
        <Banner tone="dim" icon={ICON.warning}><strong>Text only</strong> no semantic search for this query: the embedding endpoint did not answer</Banner>
      {/if}
      {#if hits.length === 0}
        <Empty>Nothing matches this search.{#snippet action()}<button class="lnk" type="button" onclick={() => (query = '')}>Clear search</button>{/snippet}</Empty>
      {:else}
        {#each hits as h (h.id)}
          <a class="qrow gutter tone-none" href="/docs/{channel}/{h.slug}">
            <span class="age"></span>
            <span class="gi" aria-hidden="true">{docIcon(h)}</span>
            <div>
              <div class="ti">{h.title}</div>
              <div class="qrow-meta">
                <span class="chip solid">{kindLabel(kindOf(h.slug ?? '', kinds), kinds)}</span>
                {#if h.format === 'html'}<span class="chip solid">HTML</span>{/if}
                <span class="snip">{h.text}</span>
              </div>
            </div>
          </a>
        {/each}
      {/if}
    </section>
  {:else}
    <LoadGate {status} what="documents" onretry={retry} retrying={store.loads.channels.loaded ? listing.pending : store.refetching}>
      {#if live.length === 0 && !showArchived}
        <div class="empty">
          <div>No documents on {channel || 'this channel'} yet.</div>
          <div class="empty-acts">
            <button class="btn" type="button" onclick={() => { creating = true; importing = false }}>Write Markdown</button>
            <button class="lnk" type="button" onclick={() => { importing = true; creating = false }}>Import HTML</button>
          </div>
          <small><code>tracon doc import &lt;dir&gt;</code> brings a directory of Markdown in.</small>
        </div>
      {/if}
      <div class="lanes">
        {#each liveGroups as [kind, list] (kind)}
          <section class="lane">
            <SectionHeader variant="pill" detail={list.length} hint={hint(kind)}>{label(kind)}</SectionHeader>
            {#each list as d (d.id)}{@render row(d, 'none')}{/each}
          </section>
        {/each}
        <section class="lane">
            <SectionHeader variant="pill" detail={showArchived ? archivedDocs.length : undefined}>
              archived
              {#snippet aside()}<button class="lnk" type="button" aria-expanded={showArchived} onclick={() => (showArchived = !showArchived)}>{showArchived ? 'hide' : 'show'}</button>{/snippet}
            </SectionHeader>
            {#if showArchived}
              {#each archivedDocs as d (d.id)}{@render row(d, 'dim')}{:else}<Empty>Nothing archived on {channel || 'this channel'}.</Empty>{/each}
            {/if}
        </section>
      </div>
    </LoadGate>
  {/if}
</div>

{#snippet row(d: Document, tone: 'none' | 'dim')}
  <a class="qrow gutter tone-{tone}" href="/docs/{d.channel}/{d.slug}">
    <span class="age">{formatAge(d.updated_ms, clock.now)}</span>
    <span class="gi" aria-hidden="true">{docIcon(d)}</span>
    <div>
      <div class="ti">{d.title}</div>
      <div class="qrow-meta">
        {#if d.slug.startsWith('plan-')}<span>plan</span>{:else}<code>{d.slug}</code>{/if}
        {#if d.format === 'html'}<span class="chip solid">HTML</span>{/if}
        {#if d.pinned}<span class="chip solid">pinned</span>{/if}
      </div>
    </div>
  </a>
{/snippet}

<style>
  .page {
    display: grid;
    gap: 14px;
    min-width: 0;
  }
  .lanes {
    display: grid;
    gap: 14px;
  }
  .lane {
    display: grid;
    gap: 4px;
  }
  .search {
    min-width: 0;
  }
  .slugform {
    display: grid;
    grid-template-columns: minmax(0, 420px) auto;
    justify-content: start;
    gap: 8px;
    align-items: end;
  }
  .slugform .kinds {
    grid-column: 1 / -1;
    font: 12px var(--sans);
    color: var(--dim);
  }
  .hits .snip {
    color: var(--dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
    flex: 1 1 0;
  }
  .empty code {
    font: 12px var(--mono);
  }
  .empty-acts {
    display: flex;
    justify-content: center;
    gap: 14px;
    align-items: center;
    margin: 12px 0 6px;
    flex-wrap: wrap;
  }
  .empty small {
    color: var(--ink2);
  }
  @media (max-width: 700px) {
    .search {
      flex-basis: 100%;
      order: -1;
    }
    .slugform {
      grid-template-columns: minmax(0, 1fr);
      justify-content: stretch;
    }
  }
</style>
