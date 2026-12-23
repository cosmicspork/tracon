<script lang="ts">
  // The one non-subscription onboarding path: an OpenAI-compatible or
  // Anthropic-compatible upstream, keyed by an API key. Two calls in
  // sequence — seal the key first (`/api/credentials/import`), then register
  // the provider naming it (`POST /api/providers`) — so a failed second step
  // never leaves an orphaned, unfindable credential.
  import { api } from '../../lib/api'
  import { providerChannelSeed } from '../../lib/channel'
  import { credentialImportToml, normalizeProviderName, providerRefusal, PROVIDER_SHAPES } from '../../lib/providers'
  import { store } from '../../lib/store.svelte'

  let { onCancel, onCreated }: { onCancel: () => void; onCreated: (name: string) => void } = $props()

  let name = $state('')
  let shape = $state<string>(PROVIDER_SHAPES[0].value)
  let upstream = $state('')
  let apiKey = $state('')
  let busy = $state(false)
  let error = $state('')
  /** What the node refused, by the field it names (`name`, `upstream`,
      `providers.<name>.upstream`, a credential's name). */
  let fields = $state<Record<string, string[]>>({})
  function refusedAt(field: string): string[] {
    return fields[field] ?? []
  }

  const cleanName = $derived(normalizeProviderName(name))
  const valid = $derived(cleanName.length > 0 && upstream.trim().length > 0 && apiKey.trim().length > 0)

  async function submit() {
    if (!valid || busy) return
    busy = true
    error = ''
    fields = {}
    try {
      const channels = providerChannelSeed({
        nodeDefault: store.node?.default_channel,
        channels: store.channels,
        nodeId: store.node?.id ?? '',
      })
      const toml = credentialImportToml(cleanName, apiKey.trim(), channels)
      await api.importCredentials(toml)
      await api.createProvider({
        name: cleanName,
        upstream: upstream.trim(),
        shape,
        credential: cleanName,
      })
      onCreated(cleanName)
    } catch (e) {
      ;({ error, fields } = providerRefusal(e))
    } finally {
      busy = false
    }
  }
</script>

<div class="form on-s2">
  <p class="note">Sealed on arrival; never shown again or passed to the harness.</p>
  <div class="fgrid">
    <label class="field">
      <span>Name</span>
      <input class="input mono" bind:value={name} placeholder="openrouter" spellcheck="false" disabled={busy} />
      <small>Lowercase · shown as {cleanName || '<name>'}/&lt;model&gt;</small>
      {#each refusedAt('name') as message (message)}<small class="bad" role="alert">{message}</small>{/each}
    </label>
    <label class="field">
      <span>Shape</span>
      <select class="select" bind:value={shape} disabled={busy}>
        {#each PROVIDER_SHAPES as s (s.value)}
          <option value={s.value}>{s.label}</option>
        {/each}
      </select>
      <small>Sets the key's headers and paths.</small>
      {#each refusedAt('shape') as message (message)}<small class="bad" role="alert">{message}</small>{/each}
    </label>
  </div>
  <div class="fgrid"><label class="field s2">
    <span>Upstream</span>
    <input class="input mono" bind:value={upstream} placeholder="https://openrouter.ai/api" spellcheck="false" disabled={busy} />
    <small>Without <code>/v1</code>, which is added to each request. Joins the egress allowlist.</small>
    {#each refusedAt('upstream') as message (message)}<small class="bad" role="alert">{message}</small>{/each}
  </label>
  <label class="field">
    <span>API key</span>
    <input class="input mono" type="password" bind:value={apiKey} disabled={busy} autocomplete="off" />
  </label></div>
  {#if error}<small class="bad">{error}</small>{/if}
  <div class="custom-acts">
    <button class="lnk" type="button" onclick={onCancel} disabled={busy}>Cancel</button>
    <button class="btn p" type="button" onclick={submit} disabled={!valid || busy}>
      {busy ? 'Saving…' : 'Save provider'}
    </button>
  </div>
</div>

<style>
  .form {
    display: grid;
    gap: 12px;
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
  }
  .custom-acts {
    display: flex;
    align-items: center;
    gap: 14px;
    justify-content: flex-end;
  }
</style>
