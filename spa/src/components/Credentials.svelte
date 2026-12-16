<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  // What the broker holds — names, kinds, bindings, key names, never a value —
  // and a Share that hands one to another member, sealed to it over the hub.
  // The step that used to need a terminal on the sharing node. Importing one
  // from TOML sits at the top, since it takes any credential, not only a
  // forge token.
  import { api } from '../lib/api'
  import { autogrow } from '../lib/autogrow'
  import { store } from '../lib/store.svelte'
  import { credentialReach } from '../lib/credentials'
  import type { CredentialSummary } from '../lib/types'

  let creds = $state<CredentialSummary[]>([])
  let loaded = $state(false)
  let to = $state<Record<string, string>>({})
  let busy = $state<string | null>(null)
  let errors = $state<Record<string, string>>({})
  let shared = $state<Record<string, string>>({})
  let confirming = $state<CredentialSummary | null>(null)
  let toml = $state('')
  let importing = $state(false)
  let importError = $state('')
  let imported = $state<string[]>([])

  // `version` moves when the Forge tokens card saves or removes one;
  // `onchange` tells it this card imported or shared one. A share changes
  // the peer copies its rows warn about.
  let { version = 0, onchange, scope }: { version?: number; onchange?: () => void; scope?: string } = $props()

  let local = $state(0)
  $effect(() => {
    void version
    void local
    api
      .credentials()
      .then((d) => (creds = d.credentials))
      .catch(() => (creds = []))
      .finally(() => (loaded = true))
  })

  const peers = $derived(store.nodes.filter((n) => !n.is_self && n.reachable))

  function reviewShare(c: CredentialSummary) {
    if (!to[c.name] || busy) return
    errors = { ...errors, [c.name]: '' }
    confirming = c
  }

  async function share(c: CredentialSummary) {
    const target = to[c.name]
    if (!target || busy) return
    busy = c.name
    errors = { ...errors, [c.name]: '' }
    const updating = c.nodes.includes(target)
    try {
      await api.shareCredential(c.name, target)
      const node = store.nodes.find((candidate) => candidate.id === target)?.name ?? target
      shared = {
        ...shared,
        [c.name]: updating ? `updated copy on ${node}` : `handed to ${node}`,
      }
      confirming = null
      if (onchange) onchange()
      else local += 1
    } catch (e) {
      errors = { ...errors, [c.name]: e instanceof Error ? e.message : String(e) }
    } finally {
      busy = null
    }
  }

  async function importCredential() {
    if (!toml.trim() || importing) return
    importing = true
    importError = ''
    imported = []
    try {
      imported = (await api.importCredentials(toml)).imported
      toml = ''
      if (onchange) onchange()
      else local += 1
    } catch (caught) {
      importError = caught instanceof Error ? caught.message : String(caught)
    } finally {
      importing = false
    }
  }
  let importOpen = $state(false)
</script>

<Card title="Credentials" {scope} note="Credentials on the serving node, by name. Sharing seals a copy to one peer.">
  {#snippet actions()}
    <span class="count">{creds.length} held</span>
    <button class="lnk" aria-expanded={importOpen} onclick={() => (importOpen = !importOpen)}>Import credential</button>
  {/snippet}
  {#if importOpen}
    <div class="sub import">
      <label class="field">
        <span>Credential TOML</span>
        <textarea
          class="input mono grow"
          bind:value={toml}
          use:autogrow={toml}
          rows="6"
          spellcheck="false"
          placeholder={'[credentials.name]\nchannels = ["personal"]\n[credentials.name.env]\nTOKEN = "…"'}
        ></textarea>
        <small>Sealed on arrival. Share to a peer from its row.</small>
      </label>
      <div class="form-acts">
        <button class="btn" onclick={importCredential} disabled={!toml.trim() || importing}>
          {importing ? 'Sealing…' : 'Import credential'}
        </button>
        {#if imported.length}<small class="note ok">Sealed {imported.join(', ')}.</small>{/if}
      </div>
      {#if importError}<small class="note crit" role="alert">{importError}</small>{/if}
    </div>
  {/if}
  {#if creds.length > 0}
  <div class="srows">
    {#each creds as c (c.name)}
      {@const target = to[c.name]}
      {@const targetName = peers.find((node) => node.id === target)?.name ?? target}
      {@const reach = credentialReach(c)}
      <div class="srow cred" class:tone-wait={confirming?.name === c.name}>
        <div class="grow">
          <div class="nm">{c.name} <span class="kind">{c.kind}{c.provider ? ` · ${c.provider}` : ''}{c.identity ? ` · ${c.identity}` : ''}</span></div>
          <div class="qrow-meta">
            {#if c.channels.length}<span>{c.channels.join(', ')}</span>{:else}<span class="chip off">no channel · unusable until bound</span>{/if}
            <span>{c.nodes.length === 0 ? 'serving node only' : `${c.nodes.length} peer cop${c.nodes.length === 1 ? 'y' : 'ies'}`}</span>
            {#if c.env_keys.length}<span>{#each c.env_keys as k, i (k)}{i ? ', ' : ''}<code>{k}</code>{/each}</span>{/if}
            {#if reach}<span title={reach}>{reach}</span>{/if}
          </div>
          {#if confirming?.name === c.name}
            <div class="body">
              Send {c.name} sealed to {targetName}? {c.nodes.includes(target) ? 'It replaces that peer’s saved copy.' : 'It creates a new saved copy there.'} The serving-node source remains unchanged.
            </div>
          {/if}
          {#if shared[c.name]}<div class="body note ok">{shared[c.name]}</div>{/if}
          {#if errors[c.name]}<div class="body note crit">{errors[c.name]}</div>{/if}
        </div>
        {#if peers.length > 0}
          <div class="ra">
            {#if confirming?.name === c.name}
              <button class="btn p" onclick={() => share(c)} disabled={busy === c.name}>{busy === c.name ? 'Sending…' : 'Confirm sealed share'}</button>
              <button class="lnk" onclick={() => (confirming = null)} disabled={busy === c.name}>Cancel</button>
            {:else}
              <select class="select" aria-label="Share {c.name} to" bind:value={to[c.name]}>
                <option value="" disabled selected>Share sealed copy to…</option>
                {#each peers as p (p.id)}
                  <option value={p.id}>{p.name}{c.nodes.includes(p.id) ? ' · has a copy' : ''}</option>
                {/each}
              </select>
              <button class="lnk" onclick={() => reviewShare(c)} disabled={busy === c.name || !target}>Review share</button>
            {/if}
          </div>
        {/if}
      </div>
    {/each}
  </div>
  {:else if loaded}
  <p class="note">No credentials held yet.</p>
  {/if}
</Card>

<style>
  .count {
    font: 12px var(--mono);
    color: var(--dim);
  }
  .kind {
    font: 400 11.5px var(--mono);
    color: var(--dim);
    margin-left: 6px;
  }
</style>
