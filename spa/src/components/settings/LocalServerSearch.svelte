<script lang="ts">
  // After a local server is saved: search channels with one of its models
  // (`embed.model`, #1670), if the operator picks any. The model is asked for
  // one embedding first, since only llama.cpp marks the ones that embed.
  import ChannelChoice from '../ChannelChoice.svelte'
  import { api } from '../../lib/api'
  import type { LocalServer } from '../../lib/local-server'
  import type { ChannelInfo } from '../../lib/types'

  let {
    server,
    provider,
    key,
    choices,
    onDone,
  }: { server: LocalServer; provider: string; key: string; choices: ChannelInfo[]; onDone: () => void } = $props()

  const models = $derived(server.embeddings.length ? server.embeddings : server.models.map((m) => m.id))
  let picked = $state('')
  const model = $derived(picked || (server.embeddings[0] ?? ''))
  let channels = $state<string[]>([])
  let busy = $state(false)
  let error = $state('')

  async function use() {
    if (!model || !channels.length || busy) return
    busy = true
    error = ''
    try {
      const tried = await api.localServerEmbeds(server.upstream, key, model)
      if (tried.error) {
        error = `${model} did not embed: ${tried.error}`
        return
      }
      for (const channel of channels) {
        await api.createChannel(channel)
        // The provider is in use once the node restarts, so what the node
        // says of reaching it now is not worth showing.
        await api.putChannelBindings(channel, { 'embed.model': `${provider}/${model}` })
      }
      onDone()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

<div class="form on-s2">
  <p class="note">
    <b>{provider}</b> is saved. It can also embed the memories and documents of a channel, so search there finds what means the same and not only the same words. This starts once the node restarts.
  </p>
  <label class="field">
    <span>Embedding model</span>
    <select class="select" value={model} onchange={(e) => (picked = e.currentTarget.value)} disabled={busy}>
      {#if !server.embeddings.length}<option value="" disabled>choose a model</option>{/if}
      {#each models as id (id)}<option value={id}>{id}</option>{/each}
    </select>
    {#if !server.embeddings.length}<small>The server does not say which of its models embed. The one you pick is tried first.</small>{/if}
  </label>
  <ChannelChoice legend="Channels to search with it" {choices} selected={channels} onchange={(next) => (channels = next)} disabled={busy} />
  {#if error}<small class="bad" role="alert">{error}</small>{/if}
  <div class="acts">
    <button class="lnk" type="button" onclick={onDone} disabled={busy}>Not now</button>
    <button class="btn p" type="button" onclick={use} disabled={!model || !channels.length || busy}>{busy ? 'Trying the model…' : 'Use for search'}</button>
  </div>
</div>

<style>
  .form {
    display: grid;
    gap: 12px;
    min-width: 0;
    background: var(--s2);
    border-radius: 4px;
    padding: 16px;
  }
  .note {
    margin: 0;
    max-width: 62ch;
    color: var(--ink2);
    font-size: 13px;
  }
  .bad {
    color: var(--crit);
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    align-items: center;
    gap: 14px;
    justify-content: flex-end;
  }
</style>
