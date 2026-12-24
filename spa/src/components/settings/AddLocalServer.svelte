<script lang="ts">
  // A model server the operator runs (llama.cpp, Ollama, LM Studio), added
  // as a provider: the node looks on its own machine when this opens, or
  // checks a typed URL, and only a server that listed its models is saved.
  // What is written is what API key / custom writes. In Labs: `local-server`.
  import { onMount } from 'svelte'
  import ChannelChoice from '../ChannelChoice.svelte'
  import LocalServerSearch from './LocalServerSearch.svelte'
  import { api } from '../../lib/api'
  import { providerChannelSeed } from '../../lib/channel'
  import { contextOf, countModels, NO_KEY, onLoopback, type LocalServer } from '../../lib/local-server'
  import { credentialImportToml, normalizeProviderName, providerRefusal } from '../../lib/providers'
  import { labs } from '../../lib/labs.svelte'
  import { store } from '../../lib/store.svelte'

  let { onCancel, onCreated }: { onCancel: () => void; onCreated: (name: string) => void } = $props()

  const nodeName = $derived(store.node?.name ?? 'this node')
  const nodeId = $derived(store.node?.id ?? '')

  let looking = $state(true)
  let pod = $state(false)
  let found = $state<LocalServer[]>([])
  let lookError = $state('')

  let upstream = $state('')
  let apiKey = $state('')
  let name = $state('')
  let checked = $state<LocalServer | null>(null)
  /** What `checked` was asked with: an edit since then needs another check. */
  let checkedWith = $state({ upstream: '', key: '' })
  let checking = $state(false)
  let checkError = $state('')

  let saving = $state(false)
  /** Saved, and asking which channels to search with it. */
  let saved = $state<LocalServer | null>(null)
  let error = $state('')
  let fields = $state<Record<string, string[]>>({})

  const choices = $derived.by(() => {
    const open = store.channels.filter((c) => !c.archived)
    const member = open.filter((c) => c.nodes.includes(nodeId))
    return member.length ? member : open
  })
  let chosen = $state<string[] | null>(null)
  const channels = $derived(
    chosen ?? providerChannelSeed({ nodeDefault: store.node?.default_channel, channels: store.channels, nodeId }),
  )

  const busy = $derived(checking || saving)
  const current = $derived(checked && checkedWith.upstream === upstream.trim() && checkedWith.key === apiKey.trim() ? checked : null)
  const ready = $derived(current && !current.error ? current : null)
  const cleanName = $derived(normalizeProviderName(name))
  const valid = $derived(!!ready && cleanName.length > 0 && channels.length > 0)

  onMount(() => {
    void look()
  })

  async function look() {
    looking = true
    lookError = ''
    try {
      const answer = await api.findLocalServers()
      pod = answer.pod
      found = answer.servers
    } catch (e) {
      lookError = e instanceof Error ? e.message : String(e)
    } finally {
      looking = false
    }
  }

  /** Take `server` as the one the form is about. */
  function take(server: LocalServer, key: string) {
    upstream = server.upstream
    checked = server
    checkedWith = { upstream: server.upstream, key }
    if (server.name) name = server.name
    error = ''
    fields = {}
  }

  function pick(server: LocalServer) {
    apiKey = ''
    checkError = ''
    take(server, '')
  }

  async function check() {
    if (!upstream.trim() || busy) return
    checking = true
    checkError = ''
    const key = apiKey.trim()
    try {
      take(await api.checkLocalServer(upstream.trim(), key), key)
    } catch (e) {
      checked = null
      checkError = e instanceof Error ? e.message : String(e)
    } finally {
      checking = false
    }
  }

  async function save() {
    if (!valid || !ready || busy) return
    saving = true
    error = ''
    fields = {}
    try {
      await api.importCredentials(credentialImportToml(cleanName, apiKey.trim() || NO_KEY, channels))
      await api.createProvider({ name: cleanName, upstream: ready.upstream, shape: 'openai', credential: cleanName })
      // Which of its models embed is worth asking only where a channel can
      // be given one (#1670, in Labs).
      const some = ready.embeddings.length + ready.models.length > 0
      if (some && labs.on('channel-embedding')) saved = ready
      else onCreated(cleanName)
    } catch (e) {
      ;({ error, fields } = providerRefusal(e))
    } finally {
      saving = false
    }
  }
</script>

{#if saved}
  <LocalServerSearch server={saved} provider={cleanName} key={apiKey.trim()} choices={choices.filter((c) => channels.includes(c.name))} onDone={() => onCreated(cleanName)} />
{:else}
<div class="form on-s2">
  <div class="found" aria-live="polite">
    {#if looking}
      <p class="note">Looking on {nodeName}'s own machine…</p>
    {:else if pod}
      <p class="note">{nodeName} runs in a pod, so its own machine is only that pod and there is nothing to look for there. Give the server's address below.</p>
    {:else if lookError}
      <p class="bad" role="alert">{lookError}</p>
    {:else if found.length}
      <p class="note">Found on {nodeName}'s own machine:</p>
      {#each found as server (server.upstream)}
        <button class="server" class:on={current?.upstream === server.upstream} type="button" onclick={() => pick(server)} disabled={busy || !!server.provider}>
          <b>{server.provider ?? server.name}</b>
          <code>{server.upstream}</code>
          <span>{server.provider ? 'already added' : server.needs_key ? 'needs a key' : countModels(server)}</span>
        </button>
      {/each}
    {:else}
      <p class="note">
        Nothing found on {nodeName}'s own machine at the usual ports of llama.cpp, Ollama and LM Studio. Start the server, or give its address below.
        <button class="lnk" type="button" onclick={look} disabled={busy}>Look again</button>
      </p>
    {/if}
  </div>

  <div class="fgrid">
    <label class="field">
      <span>Address</span>
      <input class="input mono" bind:value={upstream} placeholder="http://192.168.1.20:9931" spellcheck="false" disabled={busy} />
      <small>As {nodeName} reaches it.</small>
      {#each fields.upstream ?? [] as message (message)}<small class="bad" role="alert">{message}</small>{/each}
    </label>
    <label class="field">
      <span>API key</span>
      <input class="input mono" type="password" bind:value={apiKey} placeholder="none" disabled={busy} autocomplete="off" />
      <small>Only for a server started with one.</small>
    </label>
  </div>
  <div class="check">
    <button class="btn" type="button" onclick={check} disabled={!upstream.trim() || busy}>{checking ? 'Checking…' : 'Check'}</button>
    {#if checkError}
      <span class="bad" role="alert">{checkError}</span>
    {:else if current?.needs_key && !checkedWith.key}
      <span class="bad" role="alert">This server needs a key. Enter it and check again.</span>
    {:else if current?.error}
      <span class="bad" role="alert">{current.error}</span>
    {:else if !ready}
      <span class="note">The server has to list its models before it is saved.</span>
    {/if}
  </div>

  {#if ready}
    <div class="models">
      <span class="note">{countModels(ready)}{ready.provider ? ` · already added as ${ready.provider}` : ''}</span>
      {#if ready.models.length}
        <ul>
          {#each ready.models as model (model.id)}<li><code>{model.id}</code><small>{contextOf(model)}</small></li>{/each}
        </ul>
      {/if}
      {#if ready.embeddings.length}
        <small>Not offered to sessions, as they only make embeddings: {ready.embeddings.join(', ')}</small>
      {/if}
      {#if ready.models.some((m) => !m.context)}
        <small>Where the server does not say, set the context in the provider's models after saving.</small>
      {/if}
    </div>
    <label class="field">
      <span>Name</span>
      <input class="input mono" bind:value={name} spellcheck="false" disabled={busy} />
      <small>Lowercase · shown as {cleanName || '<name>'}/&lt;model&gt;</small>
      {#each fields.name ?? [] as message (message)}<small class="bad" role="alert">{message}</small>{/each}
    </label>
    <ChannelChoice legend="Channels that may use it" {choices} selected={channels} onchange={(next) => (chosen = next)} disabled={busy} />
    {#if !onLoopback(ready.upstream)}
      <p class="note">Saving adds this address to the egress allowlist, which sandboxes use too: a session here could then reach that machine directly.</p>
    {/if}
  {/if}

  {#if error}<small class="bad" role="alert">{error}</small>{/if}
  <div class="acts">
    <button class="lnk" type="button" onclick={onCancel} disabled={busy}>Cancel</button>
    <button class="btn p" type="button" onclick={save} disabled={!valid || busy}>{saving ? 'Saving…' : 'Save provider'}</button>
  </div>
</div>
{/if}

<style>
  .form,
  .found,
  .models {
    display: grid;
    gap: 12px;
    min-width: 0;
  }
  .form {
    background: var(--s2);
    border-radius: 4px;
    padding: 16px;
  }
  .found,
  .models {
    gap: 8px;
  }
  .note {
    margin: 0;
    max-width: 62ch;
    color: var(--ink2);
    font-size: 13px;
  }
  .bad {
    margin: 0;
    color: var(--crit);
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .server {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 14px;
    background: var(--s1);
    border: 1px solid transparent;
    border-radius: 4px;
    padding: 11px 14px;
    color: var(--ink);
    font: 13px var(--sans);
    text-align: left;
    cursor: pointer;
  }
  .server.on {
    border-color: var(--acc);
  }
  .server:disabled {
    cursor: not-allowed;
    color: var(--ink2);
  }
  .server span {
    margin-left: auto;
    color: var(--ink2);
  }
  .check {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 14px;
  }
  .models ul {
    display: grid;
    gap: 4px;
    margin: 0;
    padding: 0;
    max-height: 220px;
    overflow-y: auto;
    list-style: none;
  }
  .models li {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 2px 14px;
  }
  .models small {
    color: var(--ink2);
  }
  .models code {
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    align-items: center;
    gap: 14px;
    justify-content: flex-end;
  }
</style>
