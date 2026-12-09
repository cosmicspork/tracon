<script lang="ts">
  import ChannelChoice from './ChannelChoice.svelte'
  import { api } from '../lib/api'
  import { store } from '../lib/store.svelte'
  import type { CredentialSummary } from '../lib/types'

  // `version` moves when the Credentials card imports one; `onchange` tells
  // it a token was saved or removed here.
  let { version = 0, onchange }: { version?: number; onchange?: () => void } = $props()

  type ForgeName = 'github' | 'gitlab'
  const forges: { forge: ForgeName; name: 'gh' | 'glab'; label: string }[] = [
    { forge: 'github', name: 'gh', label: 'GitHub' },
    { forge: 'gitlab', name: 'glab', label: 'GitLab' },
  ]

  let credentials = $state<CredentialSummary[]>([])
  let loading = $state(true)
  let editing = $state<Record<ForgeName, boolean>>({ github: false, gitlab: false })
  let token = $state<Record<ForgeName, string>>({ github: '', gitlab: '' })
  let selected = $state<Record<ForgeName, string[]>>({ github: [], gitlab: [] })
  let busy = $state<ForgeName | null>(null)
  let errors = $state<Record<ForgeName, string>>({ github: '', gitlab: '' })
  let notices = $state<Record<ForgeName, string>>({ github: '', gitlab: '' })
  let confirming = $state<ForgeName | null>(null)

  async function refetch() {
    try {
      credentials = (await api.credentials()).credentials
    } finally {
      loading = false
    }
  }
  $effect(() => {
    void version
    void refetch()
  })

  function current(name: string): CredentialSummary | undefined {
    return credentials.find((credential) => credential.name === name)
  }

  function pinnedToPeers(summary: CredentialSummary | undefined): boolean {
    return Boolean(
      summary?.nodes.some((node) => node !== store.node?.id),
    )
  }

  function edit(forge: ForgeName, summary: CredentialSummary | undefined) {
    token = { ...token, [forge]: '' }
    selected = {
      ...selected,
      [forge]: summary?.channels.length
        ? [...summary.channels]
        : store.channels.filter((channel) => !channel.archived).map((channel) => channel.name),
    }
    errors = { ...errors, [forge]: '' }
    notices = { ...notices, [forge]: '' }
    editing = { ...editing, [forge]: true }
    confirming = null
  }

  function cancelEdit(forge: ForgeName) {
    token = { ...token, [forge]: '' }
    editing = { ...editing, [forge]: false }
    errors = { ...errors, [forge]: '' }
  }

  async function save(forge: ForgeName) {
    const value = token[forge].trim()
    if (!value || busy) return
    busy = forge
    errors = { ...errors, [forge]: '' }
    notices = { ...notices, [forge]: '' }
    try {
      await api.putForgeCredential(forge, value, selected[forge])
      token = { ...token, [forge]: '' }
      selected = { ...selected, [forge]: [] }
      editing = { ...editing, [forge]: false }
      notices = { ...notices, [forge]: 'Token saved.' }
      if (onchange) onchange()
      else await refetch()
    } catch (caught) {
      errors = { ...errors, [forge]: caught instanceof Error ? caught.message : String(caught) }
    } finally {
      busy = null
    }
  }

  async function remove(forge: ForgeName) {
    if (busy) return
    busy = forge
    errors = { ...errors, [forge]: '' }
    notices = { ...notices, [forge]: '' }
    try {
      await api.deleteForgeCredential(forge)
      confirming = null
      token = { ...token, [forge]: '' }
      selected = { ...selected, [forge]: [] }
      editing = { ...editing, [forge]: false }
      notices = { ...notices, [forge]: 'Token removed from this node.' }
      if (onchange) onchange()
      else await refetch()
    } catch (caught) {
      errors = { ...errors, [forge]: caught instanceof Error ? caught.message : String(caught) }
    } finally {
      busy = null
    }
  }
</script>

<div class="srows forge-list">
  {#each forges as forge (forge.forge)}
    {@const summary = current(forge.name)}
    {@const peerCopies = pinnedToPeers(summary)}
    <div class="srow forge-row" class:tone-crit={confirming === forge.forge}>
      <div class="grow">
        <div class="nm">
          {forge.label} <span class="kind">{forge.name}</span>
          {#if loading}<span class="chip off">checking…</span>{:else if summary}<span class="chip">token saved</span>{:else}<span class="chip off">no token</span>{/if}
        </div>
        {#if summary && !loading}
          <div class="qrow-meta">
            <span>allowed in {summary.channels.join(', ') || 'no channels'}</span>
            <span>source: the serving node</span>
            <span
              >{summary.nodes.length === 0
                ? 'no peer copies'
                : `${summary.nodes.length} peer cop${summary.nodes.length === 1 ? 'y' : 'ies'} sealed separately`}</span
            >
          </div>
        {/if}

        {#if editing[forge.forge]}
          <div class="editor">
            <label class="field">
              <span>{summary ? `New ${forge.label} token` : `${forge.label} token`}</span>
              <input
                class="input mono"
                type="password"
                autocomplete="new-password"
                spellcheck="false"
                bind:value={token[forge.forge]}
              />
            </label>
            <ChannelChoice
              legend="Channels this token may serve"
              choices={store.channels}
              selected={selected[forge.forge]}
              onchange={(next) => (selected = { ...selected, [forge.forge]: next })}
            />
            {#if peerCopies}
              <small class="note">Peer copies keep the old token.</small>
            {/if}
            <div class="form-acts">
              <button
                class="btn p"
                onclick={() => save(forge.forge)}
                disabled={!token[forge.forge].trim() || selected[forge.forge].length === 0 || busy !== null}
              >{busy === forge.forge ? 'Saving…' : 'Save token'}</button>
              <button class="lnk" onclick={() => cancelEdit(forge.forge)} disabled={busy !== null}>Cancel</button>
            </div>
          </div>
        {:else if confirming === forge.forge}
          <div class="body">
            <b>Remove {forge.label} token from the serving node?</b>
            New work here can no longer use it. Existing peer copies remain unchanged.
            {#if peerCopies}Peer copies must be removed separately on those nodes.{/if}
          </div>
        {/if}
        {#if notices[forge.forge]}<div class="body note ok" role="status">{notices[forge.forge]}</div>{/if}
        {#if errors[forge.forge]}<div class="body note crit" role="alert">{errors[forge.forge]}</div>{/if}
      </div>
      {#if !editing[forge.forge]}
        <div class="ra">
          {#if confirming === forge.forge}
            <button class="btn d" onclick={() => remove(forge.forge)} disabled={busy !== null}
              >{busy === forge.forge ? 'Removing…' : 'Remove token'}</button
            >
            <button class="lnk" onclick={() => (confirming = null)} disabled={busy !== null}>Cancel</button>
          {:else}
            <button class="lnk" onclick={() => edit(forge.forge, summary)} disabled={busy !== null}
              >{summary ? 'Replace' : 'Add token'}</button
            >
            {#if summary}
              <button class="lnk d" onclick={() => (confirming = forge.forge)} disabled={busy !== null}>Remove</button>
            {/if}
          {/if}
        </div>
      {/if}
    </div>
  {/each}
</div>

<style>
  .kind {
    font: 400 11.5px var(--mono);
    color: var(--dim);
    margin: 0 6px;
  }
  .editor {
    display: grid;
    gap: 10px;
    margin-top: 10px;
    max-width: 520px;
  }
</style>
