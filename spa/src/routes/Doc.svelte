<script lang="ts">
  import HtmlImport from '../components/HtmlImport.svelte'
  import { Banner, Placeholder } from '@tracon/ui/svelte'
  import { shortHash } from '../lib/names'
  import Name from '../components/Name.svelte'
  import { api, ApiError, DocConflict } from '../lib/api'
  import { autogrow } from '../lib/autogrow'
  import { clock } from '../lib/clock.svelte'
  import { kindLabel, kindOf } from '../lib/docs'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { render } from '../lib/markdown'
  import { router } from '../lib/router.svelte'
  import { store } from '../lib/store.svelte'
  import { surface } from '../lib/surface.svelte'
  import type { DocKindInfo, Document } from '../lib/types'

  let { channel, slug, edit = false }: { channel: string; slug: string; edit?: boolean } = $props()

  let doc = $state<Document | null>(null)
  let missing = $state(false)
  let editing = $state(false)
  let draft = $state('')
  // What a new document's editor opens with: not yet a change to save.
  let seed = $state('')
  let hash = $state<string | undefined>(undefined)
  let busy = $state(false)
  let error = $state<string | null>(null)
  let loadError = $state<string | null>(null)
  let conflict = $state<{ hash: string; body: string } | null>(null)
  let changedElsewhere = $state(false)
  let loaded = $state(false)
  let previewUrl = $state<string | null>(null)
  let previewError = $state<string | null>(null)
  let replacing = $state(false)
  // Which action a refusal belongs to, for the banner's lead.
  let failed = $state('')
  // Delete asks first: the head's Delete only arms it.
  let confirmingDelete = $state(false)
  let showFiles = $state(false)
  let kinds = $state<DocKindInfo[]>([])
  $effect(() => {
    api
      .docKinds()
      .then((k) => (kinds = k.kinds))
      .catch(() => {})
  })
  const kind = $derived(kindLabel(doc?.kind ?? kindOf(slug, kinds), kinds).toLowerCase())

  async function load(keepDraft = false) {
    loadError = null
    try {
      const d = await api.doc(channel, slug)
      doc = d
      missing = false
      if (!keepDraft) {
        draft = d.body
        hash = d.hash
      }
      previewUrl = null
      previewError = null
      replacing = false
      if (d.format === 'html') {
        editing = false
        await mintPreview()
      }
    } catch (e) {
      doc = null
      if (e instanceof ApiError && e.status === 404) {
        missing = true
        if (!keepDraft) {
          seed = `# ${slug.replace(/^[a-z]+-/, '').replace(/-/g, ' ')}\n\n`
          draft = seed
          hash = undefined
        }
      } else {
        missing = false
        editing = false
        loadError = e instanceof Error ? e.message : String(e)
      }
    } finally {
      loaded = true
    }
  }

  $effect(() => {
    void channel
    void slug
    loaded = false
    editing = edit
    conflict = null
    changedElsewhere = false
    void load()
  })

  // A change from elsewhere while editing: say so, do not clobber the draft.
  let seenVersion = store.docsVersion
  $effect(() => {
    const v = store.docsVersion
    if (v === seenVersion) return
    seenVersion = v
    if (editing) changedElsewhere = true
    else void load()
  })

  const html = $derived(doc?.format === 'markdown' ? render(doc.body) : '')

  async function save() {
    busy = true
    error = null
    try {
      const d = await api.putDoc(channel, slug, draft, hash)
      doc = d
      hash = d.hash
      missing = false
      editing = false
      conflict = null
      changedElsewhere = false
      if (edit) router.go(`/docs/${channel}/${slug}`)
    } catch (e) {
      if (e instanceof DocConflict) {
        conflict = { hash: e.hash, body: e.body }
      } else {
        error = e instanceof Error ? e.message : String(e)
      }
    } finally {
      busy = false
    }
  }

  function takeTheirs() {
    if (!conflict) return
    draft = conflict.body
    hash = conflict.hash
    conflict = null
    changedElsewhere = false
  }

  function keepMine() {
    if (!conflict) return
    hash = conflict.hash
    conflict = null
    changedElsewhere = false
  }

  async function setArchived(archived: boolean) {
    if (!doc) return
    busy = true
    error = null
    failed = archived ? 'Could not archive' : 'Could not unarchive'
    try {
      const d =
        doc.format === 'html'
          ? await api.archiveDoc(channel, slug, archived)
          : await api.putDoc(channel, slug, doc.body, doc.hash, archived)
      doc = d
      hash = d.hash
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }

  async function setPinned(pinned: boolean) {
    if (!doc) return
    busy = true
    error = null
    failed = pinned ? 'Could not pin' : 'Could not unpin'
    try {
      const d =
        doc.format === 'html'
          ? await api.pinDoc(channel, slug, pinned)
          : await api.putDoc(channel, slug, doc.body, doc.hash, undefined, pinned)
      doc = d
      hash = d.hash
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }

  async function mintPreview() {
    previewUrl = null
    previewError = null
    try {
      const preview = await api.previewDoc(channel, slug)
      previewUrl = preview.url
    } catch (cause) {
      previewError = cause instanceof Error ? cause.message : String(cause)
    }
  }

  async function downloadOriginal() {
    error = null
    failed = 'Could not download'
    try {
      const { blob, filename } = await api.downloadDoc(channel, slug)
      const href = URL.createObjectURL(blob)
      const link = document.createElement('a')
      link.href = href
      link.download = filename
      link.click()
      URL.revokeObjectURL(href)
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    }
  }

  function bundleReplaced(document: Document) {
    doc = document
    hash = document.hash
    replacing = false
    void mintPreview()
  }

  async function remove() {
    if (!doc) return
    confirmingDelete = false
    busy = true
    error = null
    failed = 'Could not delete'
    try {
      await api.deleteDoc(channel, slug)
      router.go('/docs')
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

{#if !loaded}
  <Placeholder shape="detail" what="the document" />
{:else}
  <div class="page">
    <div class="crumb"><a class="lnk" href="/docs">‹ Documents</a><span>{kind} · {channel}</span></div>
    <div class="phead">
      <h1 class="h4">
        {doc?.title || slug}
        <b><code>{slug}</code>{doc ? ` · ${formatAge(doc.updated_ms, clock.now)}` : missing ? ' · new' : ''}{#if doc}{' · '}<Name id={doc.hash} label={shortHash(doc.hash)} />{/if}</b>
        {#if doc?.format === 'html'}<span class="chip solid">HTML</span>{/if}
        {#if doc?.archived}<span class="chip solid">archived</span>{/if}
        {#if doc?.pinned}<span class="chip solid">pinned</span>{/if}
      </h1>
      {#if !editing && !loadError && (doc || !surface.phone)}
        <span class="grow"></span>
        <span class="acts">
          {#if confirmingDelete}
            <span class="note crit">Delete {slug} for good?</span>
            <button class="lnk d" type="button" onclick={remove} disabled={busy}>Delete it</button>
            <button class="lnk" type="button" onclick={() => (confirmingDelete = false)}>Keep it</button>
          {:else if doc}
            {#if doc.format === 'html'}
              <button class="lnk" type="button" aria-expanded={replacing} onclick={() => (replacing = !replacing)}>Replace bundle</button>
            {/if}
            <button class="lnk" type="button" onclick={() => setPinned(!doc?.pinned)} disabled={busy}>{doc.pinned ? 'Unpin' : 'Pin'}</button>
            <button class="lnk" type="button" onclick={() => setArchived(!doc?.archived)} disabled={busy}>{doc.archived ? 'Unarchive' : 'Archive'}</button>
            <button class="lnk d" type="button" onclick={() => (confirmingDelete = true)} disabled={busy}>Delete</button>
            {#if doc.format === 'html'}
              <button class="btn" type="button" onclick={downloadOriginal}>Download original</button>
              <a class="btn p" href="/docs/{channel}/{slug}/preview">Full window</a>
            {:else}
              <button class="btn p" type="button" onclick={() => (editing = true)}>Edit</button>
            {/if}
          {:else}
            <button class="btn p" type="button" onclick={() => (editing = true)}>Write it</button>
          {/if}
        </span>
      {/if}
    </div>

    {#if error && !editing}
      <Banner tone="crit" icon={ICON.failed} role="alert"><strong>{failed || 'Failed'}</strong> {error}</Banner>
    {/if}

    {#if editing}
      <!-- The draft is as tall as what it holds, up to the window below the
           header; past that it scrolls inside, and Save and Cancel stay in view
           under it. -->
      <div class="editor">
        {#if changedElsewhere && !conflict}
          <Banner tone="dim" icon={ICON.stale_page}><strong>Changed elsewhere</strong> while you were editing · saving will show you the other version first</Banner>
        {/if}
        {#if conflict}
          <Banner icon={ICON.warning}>
            <strong>Changed elsewhere</strong> since you read it. Take theirs drops your draft; keep mine overwrites theirs.
            {#snippet action()}<button class="lnk" type="button" onclick={takeTheirs}>Take theirs</button><button class="lnk d" type="button" onclick={keepMine}>Keep mine</button>{/snippet}
          </Banner>
        {/if}
        <textarea class="input grow draft" bind:value={draft} use:autogrow={draft} spellcheck="false"></textarea>
        <div class="send">
          <button class="btn p" type="button" onclick={save} disabled={busy || loadError !== null || draft === (doc?.body ?? seed)}>Save</button>
          <button class="lnk" type="button" onclick={() => { editing = false; draft = doc?.body ?? draft; if (!doc) router.go('/docs') }}>Cancel</button>
          {#if error}<span class="note crit">{error}</span>{/if}
        </div>
      </div>
    {:else if missing}
      <div class="empty">No document <code>{slug}</code> on {channel}.{#if !surface.phone}{' '}<button class="lnk" type="button" onclick={() => (editing = true)}>Write it.</button>{/if}</div>
    {:else if loadError}
      <Banner tone="crit" icon={ICON.failed} role="alert">
        <strong>Could not load this document</strong> {loadError}
        {#snippet action()}<button class="lnk" type="button" onclick={() => void load()}>Retry</button>{/snippet}
      </Banner>
    {:else if doc?.format === 'html'}
      {#if replacing}
        <HtmlImport {channel} initialSlug={slug} ifMatch={doc.hash} onimported={bundleReplaced} oncancel={() => (replacing = false)} />
      {/if}
      {#if previewError}
        <Banner tone="crit" icon={ICON.failed}>
          <strong>Could not load the isolated preview</strong> {previewError}
          {#snippet action()}<button class="lnk" type="button" onclick={() => void mintPreview()}>Retry</button>{/snippet}
        </Banner>
      {:else if previewUrl}
        <iframe title={doc.title} src={previewUrl} sandbox="allow-scripts"></iframe>
      {/if}
      <div class="card on-s1">
        <div class="chead">
          <b>Bundle</b><span class="scope">{doc.bundle_files?.length ?? 0} files</span>
          {#if doc.bundle_files?.length}<span class="acts"><button class="lnk" type="button" aria-expanded={showFiles} onclick={() => (showFiles = !showFiles)}>{showFiles ? 'hide files' : 'show files'}</button></span>{/if}
        </div>
        <dl class="kv">
          <dt>Source</dt><dd><code>{doc.source_name}</code></dd>
          <dt>Entry</dt><dd><code>{doc.entry_path}</code></dd>
          <dt>Generation</dt><dd><Name id={doc.hash} label={shortHash(doc.hash)} /></dd>
        </dl>
        {#if showFiles && doc.bundle_files?.length}
          <table class="dt">
            <thead><tr><th>Path</th><th class="mtype">Type</th><th class="num">Bytes</th></tr></thead>
            <tbody>
              {#each doc.bundle_files as file (file.path)}
                <tr><td>{file.path}</td><td class="mtype">{file.media_type}</td><td class="num">{file.size_bytes.toLocaleString()}</td></tr>
              {/each}
            </tbody>
          </table>
        {/if}
      </div>
    {:else}
      <article class="md">{@html html}</article>
    {/if}
  </div>
{/if}

<style>
  .page {
    display: grid;
    gap: 12px;
    min-width: 0;
  }
  .acts {
    display: flex;
    align-items: center;
    gap: 14px;
    flex-wrap: wrap;
  }
  .editor {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .draft {
    font: 13px/1.5 var(--mono);
    padding: 12px 14px;
  }
  .send {
    display: flex;
    gap: 14px;
    align-items: center;
  }
  iframe { width: 100%; height: min(72vh, 900px); border: 1px solid var(--rule); border-radius: 6px; background: white; }
  @media (max-width: 700px) {
    .acts { flex-basis: 100%; }
    .mtype { display: none; }
  }
  .md {
    max-width: 72ch;
    min-width: 0;
    line-height: 1.55;
    color: var(--ink);
    /* An unbroken token or URL breaks where it must rather than widening the
       page; code blocks and tables scroll inside themselves instead. */
    overflow-wrap: anywhere;
  }
  .md :global(img) {
    max-width: 100%;
    height: auto;
  }
  .md :global(h1),
  .md :global(h2),
  .md :global(h3) {
    font-weight: 600;
    line-height: 1.25;
    margin: 1.4em 0 0.5em;
    text-wrap: balance;
  }
  .md :global(h1) {
    font-size: 22px;
    margin-top: 0.4em;
  }
  .md :global(h2) {
    font-size: 17px;
  }
  .md :global(h3) {
    font-size: 14.5px;
  }
  .md :global(p),
  .md :global(ul),
  .md :global(ol),
  .md :global(blockquote),
  .md :global(pre),
  .md :global(table) {
    margin: 0 0 0.9em;
  }
  .md :global(li) {
    margin: 0.2em 0;
  }
  /* A task list's checkbox is its marker. */
  .md :global(li:has(> input[type='checkbox'])) {
    list-style: none;
  }
  .md :global(code) {
    font: 12.5px var(--mono);
    background: var(--s1);
    border-radius: 3px;
    padding: 1px 4px;
  }
  .md :global(pre) {
    background: var(--s1);
    border-radius: 4px;
    padding: 10px 12px;
    overflow-x: auto;
  }
  .md :global(pre code) {
    background: none;
    padding: 0;
  }
  .md :global(a) {
    color: var(--acc);
  }
  .md :global(blockquote) {
    border-left: 3px solid var(--s3);
    padding-left: 12px;
    color: var(--ink2);
  }
  .md :global(table) {
    border-collapse: collapse;
    font-size: 13px;
    display: block;
    max-width: 100%;
    overflow-x: auto;
    overflow-wrap: normal;
  }
  .md :global(th),
  .md :global(td) {
    border-bottom: 1px solid var(--s2);
    padding: 5px 10px 5px 0;
    text-align: left;
    vertical-align: top;
  }
  .md :global(hr) {
    border: 0;
    border-top: 1px solid var(--s2);
    margin: 1.4em 0;
  }
</style>
