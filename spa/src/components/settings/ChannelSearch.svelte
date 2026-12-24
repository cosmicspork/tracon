<script lang="ts">
  // Settings › Channels › Search: the model a channel's memories and
  // documents are embedded with (`embed.model`, shared by its members), and
  // how its index stands on this node. In Labs (`channel-embedding`).
  import { Card } from '@tracon/ui/svelte'
  import { api } from '../../lib/api'
  import { OFF, providerOf, searchModels, searchStatus, whereTo, type ChannelEmbedding } from '../../lib/channel-search'
  import { store } from '../../lib/store.svelte'

  let { channel }: { channel: string } = $props()

  /** The select's value for typing a model id no list names. */
  const TYPED = '\u0000typed'

  let current = $state<ChannelEmbedding | null>(null)
  let failed = $state('')
  let warned = $state('')
  let busy = $state(false)
  let typing = $state(false)
  let provider = $state('')
  let typed = $state('')

  async function load(name: string) {
    try {
      const read = await api.channelEmbedding(name)
      if (name === channel) current = read
    } catch (error) {
      if (name === channel) failed = error instanceof Error ? error.message : String(error)
    }
  }

  $effect(() => {
    current = null
    failed = ''
    warned = ''
    typing = false
    void load(channel)
  })

  const status = $derived(current ? searchStatus(current) : null)
  const models = $derived(current ? searchModels(current) : [])
  const to = $derived(current?.sent_to ?? null)
  const typedAt = $derived(current?.providers.find((p) => p.name === provider) ?? null)

  // The index fills in the background; follow it while it does.
  $effect(() => {
    if (status?.tone !== 'run') return
    const name = channel
    const timer = setInterval(() => void load(name), 5000)
    return () => clearInterval(timer)
  })

  function pick(value: string) {
    if (value !== TYPED) return save(value || null)
    typing = true
    provider = current?.providers[0]?.name ?? ''
    typed = ''
  }

  async function save(model: string | null) {
    busy = true
    failed = ''
    warned = ''
    const name = channel
    try {
      await api.createChannel(name)
      const saved = await api.putChannelBindings(name, { 'embed.model': model })
      typing = false
      if (saved.embedding_error) warned = saved.embedding_error
      await Promise.all([store.refetch(), load(name)])
    } catch (error) {
      failed = error instanceof Error ? error.message : String(error)
      await load(name)
    } finally {
      busy = false
    }
  }
</script>

<Card title="Search" note={`The model ${channel}'s memories and documents are searched with, beside keywords. Shared by every member; each node embeds its own copy.`}>
  {#if failed}<p class="note crit" role="alert">{failed}</p>{/if}
  {#if current && status}
    <div class="fgrid two">
      <label class="field">
        <span>Embedding model</span>
        <select class="select" value={typing ? TYPED : (current.choice ?? '')} disabled={busy} onchange={(e) => pick(e.currentTarget.value)}>
          <option value="">as each node is set · here {current.node_model ?? 'keyword only'}</option>
          <option value={OFF}>none · keyword only</option>
          {#each models as model (model)}
            {@const at = providerOf(current, model)}
            <option value={model}>{model}{at ? ` · ${at.this_machine ? 'this machine' : at.host}` : ''}</option>
          {/each}
          {#if current.providers.length}<option value={TYPED}>another model…</option>{/if}
        </select>
        {#if !typing && to}
          <small>The channel's text {whereTo(to)}.</small>
        {:else if !current.providers.length}
          <small>No provider on this node can embed for {channel}: it takes an OpenAI-shaped one with a sign-in for this channel.</small>
        {/if}
      </label>
      <div class="field">
        <span>On this node</span>
        <p class="stands {status.tone}" role="status">{busy ? 'Asking the model…' : status.text}</p>
      </div>
    </div>
    {#if typing}
      <form class="fgrid two" onsubmit={(event) => { event.preventDefault(); void save(`${provider}/${typed.trim()}`) }}>
        <label class="field">
          <span>Provider</span>
          <select class="select" bind:value={provider} disabled={busy}>
            {#each current.providers as p (p.name)}<option value={p.name}>{p.name} · {p.this_machine ? 'this machine' : p.host}</option>{/each}
          </select>
          {#if typedAt}<small>The channel's text {whereTo(typedAt)}.</small>{/if}
        </label>
        <label class="field">
          <span>Model id</span>
          <input class="input" bind:value={typed} placeholder="text-embedding-3-small" spellcheck="false" autocomplete="off" disabled={busy} />
        </label>
        <div class="form-acts">
          <button class="btn p" type="submit" disabled={busy || !provider || !typed.trim()}>{busy ? 'Saving…' : 'Use this model'}</button>
          <button class="lnk" type="button" onclick={() => (typing = false)} disabled={busy}>Cancel</button>
        </div>
      </form>
    {/if}
    {#if warned}
      <p class="note crit" role="alert">Saved, but this node could not embed with it: {warned}</p>
    {/if}
  {:else if !failed}
    <p class="note">Reading…</p>
  {/if}
</Card>

<style>
  .stands {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .stands.off {
    color: var(--dim);
  }
  .stands.wait {
    color: var(--wait);
  }
</style>
