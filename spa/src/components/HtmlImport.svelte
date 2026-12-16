<script lang="ts">
  import { Banner } from '@tracon/ui/svelte'
  import { onMount } from 'svelte'
  import { api, DocConflict } from '../lib/api'
  import { selectHtmlFile, selectHtmlFolder, type HtmlBundleSelection } from '../lib/html-bundle'
  import { ICON } from '../lib/icons'
  import type { Document } from '../lib/types'

  let {
    channel,
    initialSlug = '',
    ifMatch,
    kinds = [],
    onimported,
    oncancel,
  }: {
    channel: string
    initialSlug?: string
    ifMatch?: string
    /** The node's document kinds, which a suggested slug keeps. */
    kinds?: string[]
    onimported: (document: Document) => void
    /** Closes the card: its own Cancel. */
    oncancel?: () => void
  } = $props()
  // The list imports a new document; the document page replaces its bundle.
  const replacing = $derived(Boolean(ifMatch))

  let selection = $state<HtmlBundleSelection | null>(null)
  let slug = $state('')
  let error = $state<string | null>(null)
  let status = $state<string | null>(null)
  let uploading = $state(false)
  let folderAvailable = $state(false)

  onMount(() => {
    slug = initialSlug
    folderAvailable = 'webkitdirectory' in document.createElement('input')
  })

  function choose(input: FileList | null, folder: boolean) {
    if (!input) return
    status = 'Validating selection…'
    error = null
    try {
      selection = folder ? selectHtmlFolder(input, kinds) : selectHtmlFile(input, kinds)
      if (!ifMatch) slug = selection.suggestedSlug
      status = 'Ready to upload'
    } catch (cause) {
      selection = null
      status = null
      error = cause instanceof Error ? cause.message : String(cause)
    }
  }

  async function upload() {
    if (!selection || !channel || !slug.trim()) return
    uploading = true
    error = null
    status = 'Uploading bundle…'
    try {
      const document = await api.importHtml(channel, slug.trim().toLowerCase(), selection, ifMatch)
      status = 'Import complete'
      onimported(document)
    } catch (cause) {
      status = null
      error =
        cause instanceof DocConflict
          ? 'The document changed since this page loaded. Reload it before replacing the bundle.'
          : cause instanceof Error
            ? cause.message
            : String(cause)
    } finally {
      uploading = false
    }
  }
</script>

<div class="card on-s1 html-import">
  <div class="chead">
    <b>{replacing ? 'Replace bundle' : 'Import HTML'}</b><span class="scope">{#if replacing}<code>{initialSlug}</code>{:else}on {channel || '…'}{/if}</span>
    {#if oncancel}<span class="acts"><button class="lnk" type="button" onclick={oncancel}>Cancel</button></span>{/if}
  </div>
  <div class="pickers">
    <label class="btn">
      Choose HTML file
      <input
        type="file"
        accept="text/html,.html,.htm"
        onchange={(event) => choose(event.currentTarget.files, false)}
      />
    </label>
    <label class:disabled={!folderAvailable} class="btn">
      Choose folder
      <input
        type="file"
        webkitdirectory
        multiple
        disabled={!folderAvailable}
        onchange={(event) => choose(event.currentTarget.files, true)}
      />
    </label>
    {#if !folderAvailable}<small class="note">Folder import unsupported here; single files work.</small>{/if}
  </div>

  {#if selection}
    <dl class="kv picked">
      <dt>Entry</dt><dd><code>{selection.entryPath}</code></dd>
      <dt>Files</dt><dd>{selection.files.length}</dd>
      <dt>Size</dt><dd>{selection.totalBytes.toLocaleString()} bytes</dd>
      <dt>Channel</dt><dd><code>{channel}</code></dd>
    </dl>
    <form class="slugform" onsubmit={(event) => { event.preventDefault(); void upload() }}>
      <label class="field"><span>Slug</span><input class="input mono" bind:value={slug} disabled={replacing} placeholder="ref-document" /></label>
      <button class="btn" type="submit" disabled={uploading || !slug.trim()}>
        {uploading ? 'Uploading…' : replacing ? 'Replace bundle' : 'Import HTML'}
      </button>
      {#if status}<small class="status">{status}</small>{/if}
    </form>
  {:else if status}
    <small class="status">{status}</small>
  {/if}
  {#if error}
    <Banner tone="crit" icon={ICON.failed} role="alert"><strong>{replacing ? 'Not replaced' : 'Not imported'}</strong> {error}</Banner>
  {/if}
</div>

<style>
  .pickers { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; }
  .pickers input[type='file'] { position: absolute; inline-size: 1px; block-size: 1px; opacity: 0; pointer-events: none; }
  .disabled { opacity: .45; cursor: not-allowed; }
  .picked { grid-template-columns: repeat(4, max-content minmax(0, max-content)); gap: 4px 10px; }
  .slugform { display: grid; grid-template-columns: minmax(0, 420px) auto; justify-content: start; gap: 8px; align-items: end; }
  .status { grid-column: 1 / -1; font: 12px var(--sans); color: var(--dim); }
  @media (max-width: 700px) {
    .picked { grid-template-columns: max-content minmax(0, 1fr); }
    .slugform { grid-template-columns: minmax(0, 1fr); justify-content: stretch; }
  }
</style>
