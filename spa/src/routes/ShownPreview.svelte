<script lang="ts">
  // One piece of shown work (`show_work`) filling the window, on the isolated
  // preview origin like the ones opened in place (ShownWork).
  import { api } from '../lib/api'

  let { channel, slug, node = '' }: { channel: string; slug: string; node?: string } = $props()
  let previewUrl = $state<string | null>(null)
  let error = $state<string | null>(null)

  $effect(() => {
    void channel
    void slug
    void node
    previewUrl = null
    error = null
    api
      .previewShown(channel, slug, node)
      .then((preview) => (previewUrl = preview.url))
      .catch((cause) => (error = cause instanceof Error ? cause.message : String(cause)))
  })
</script>

<div class="preview-window">
  <header>
    <a href="/">Home</a>
    <span>{slug}</span>
  </header>
  {#if error}
    <div class="failure">Could not load the isolated preview: {error}</div>
  {:else if previewUrl}
    <iframe title={slug} src={previewUrl} sandbox="allow-scripts"></iframe>
  {:else}
    <div class="loading">Loading preview…</div>
  {/if}
</div>

<style>
  .preview-window { min-height: 100dvh; display: grid; grid-template-rows: auto 1fr; background: var(--bg); }
  header { min-width: 0; display: flex; align-items: center; gap: 1rem; padding: .65rem 1rem; border-bottom: 1px solid var(--rule); background: var(--s1); }
  header a { font: 13px var(--sans); text-decoration: none; white-space: nowrap; flex-shrink: 0; }
  header span { font: 12.5px var(--mono); color: var(--ink2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  iframe { width: 100%; height: 100%; min-height: 0; border: 0; background: white; }
  .failure { padding: 2rem; color: var(--crit); }
  .loading { padding: 2rem; color: var(--dim); }
</style>
