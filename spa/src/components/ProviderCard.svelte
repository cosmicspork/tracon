<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { nodeDisplayName } from '../lib/names'
  import ChannelChoice from './ChannelChoice.svelte'
  import { api } from '../lib/api'
  import { providerChannelSeed } from '../lib/channel'
  import { clock } from '../lib/clock.svelte'
  import {
    browserCanClaimNode,
    desktopManagedLocal,
    openExternal,
    prepareExternalOpen,
  } from '../lib/external'
  import { formatAge, formatDuration, formatTokens } from '../lib/format'
  import {
    completionInstruction,
    disconnectLoses,
    providerLabel,
    renewalLines,
    signInAgain,
    signInAgainTakesOver,
    signInLabel,
    signIns,
    takesOver,
  } from '../lib/providers'
  import { store } from '../lib/store.svelte'
  import {
    declareOps,
    fieldFor,
    modelOps,
    rebase,
    REASONING_EFFORTS,
    sectionOps,
    shown,
    type Clash,
    type Draft,
    type Field,
    type FieldContext,
    type SaveOutcome,
  } from '../lib/config-form'
  import ConfigField from './settings/ConfigField.svelte'
  import type {
    ConfigOp,
    ModelDecl,
    CatalogueList,
    ProviderCatalogue,
    ProviderConfig,
    ProviderConnectResult,
    ProviderInfo,
    ProviderSignIn,
  } from '../lib/types'

  let {
    p,
    nodeId,
    config = null,
    editable = false,
    context = null,
    save,
  }: {
    p: ProviderInfo
    nodeId: string
    /** This provider's entry from `/api/config`: shape, upstream, and its
        declared models. Only ever passed for the serving node — a peer's
        node.toml is not something this browser reads directly, so its cards
        show no meta line and no declared-models section. */
    config?: ProviderConfig | null
    editable?: boolean
    /** node.toml as the page read it, for this provider's keys. */
    context?: FieldContext | null
    /** Send per-key operations on node.toml (`PATCH /api/config`). */
    save?: (ops: ConfigOp[], keys: string[]) => Promise<SaveOutcome>
  } = $props()

  let code = $state('')
  let apiKey = $state('')
  let busy = $state(false)
  let error = $state('')
  let justResult = $state<ProviderConnectResult | null>(null)
  let managedLocal = $state(false)
  let sameHostBrowser = $state(false)
  let shareSignIn = $state(true)
  // The operator's pick, once they touch the boxes; until then the seed.
  let chosen = $state<string[] | null>(null)
  // The sign-in whose channels are being edited, by credential.
  let editing = $state<string | null>(null)
  // Signing in again, beside the sign-ins already held, for other channels.
  let adding = $state(false)
  // A disconnect that takes the provider from channels, waiting for the
  // operator to confirm what it names.
  let confirming = $state<{ signIn: ProviderSignIn; text: string } | null>(null)
  // Signing in again for a copy another node shared, waiting for the
  // operator to confirm this node takes the sign-in over.
  let confirmingAgain = $state<{ signIn: ProviderSignIn; text: string } | null>(null)
  // The sign-in being signed in again, by credential, until it is connected.
  let again = $state<string | null>(null)

  // The declared-models editor's own local copy: edited freely, saved on
  // request. Re-seeded whenever the node's own config changes under it
  // (a fresh load elsewhere on the page, or this card's own save landing).
  // `config` is the page's `$state`, so its models are a proxy that
  // `structuredClone` refuses; a snapshot is the plain copy. Each row keeps
  // the index it was loaded at, so a save edits that model where it is.
  let models = $state<ModelDecl[]>([])
  let origins = $state<(number | null)[]>([])
  let modelsBusy = $state(false)
  let modelsError = $state('')
  let modelsSaved = $state('')

  // What the provider itself lists (`GET /api/node/catalogue`), read on the
  // serving node only: a peer's list is its own.
  let listed = $state<ProviderCatalogue | null>(null)
  let listing = $state(false)
  let listError = $state('')
  async function loadCatalogue() {
    if (!config) return
    try {
      listed = (await api.catalogue()).providers[p.name] ?? null
    } catch {
      listed = null
    }
  }
  // Which sign-in's List again is running, and whose failure shows: ''
  // for the provider's one list.
  let listingFor = $state('')
  async function listAgain(signIn = '') {
    listing = true
    listingFor = signIn
    listError = ''
    try {
      await api.refreshModels(signIn ? p.name : undefined, signIn || undefined)
    } catch (caught) {
      listError = caught instanceof Error ? caught.message : String(caught)
    }
    await loadCatalogue()
    listing = false
  }
  /** Each sign-in's own list, when the provider is signed in to more than
      one account: each lists its own models (#1523). With one, the
      provider's one list shows as before. */
  const perSignIn = $derived.by(() => {
    const own = Object.entries(listed?.sign_ins ?? {})
    return own.length > 1 ? own : []
  })
  /** Whether the provider's own list stands: discovery on and one fetch done. */
  const discovered = $derived(!!listed?.discover && !!listed?.catalogue?.fetched_ms)
  const catalogueModels = $derived(listed?.catalogue?.models ?? [])
  /** The efforts the provider lists for a model, when it lists any. */
  const effortsOf = (id: string) => catalogueModels.find((m) => m.id === id)?.efforts ?? []
  // Built-in defaults the node filled in, not lines of node.toml.
  const defaulted = $derived(!Array.isArray((context?.document as { providers?: Record<string, { models?: unknown }> } | undefined)?.providers?.[p.name]?.models))
  $effect(() => {
    const loaded = config && !(discovered && defaulted) ? $state.snapshot(config.models) : []
    models = loaded
    origins = loaded.map((_, i) => i)
    modelsSaved = ''
  })
  const modelsValid = $derived.by(() => {
    const ids = models.map((m) => m.id.trim())
    if (ids.some((id) => !id)) return false
    return new Set(ids).size === ids.length
  })
  const modelRows = $derived(models.map((model, i) => ({ origin: origins[i] ?? null, model: { ...model } })))
  const modelEdits = $derived(context ? modelOps(context, p.name, modelRows, discovered) : [])
  const modelsDirty = $derived(modelEdits.length > 0)

  function addModel() {
    models.push({ id: '', name: '' })
    origins.push(null)
  }
  function removeModel(index: number) {
    models.splice(index, 1)
    origins.splice(index, 1)
  }

  function said(outcome: SaveOutcome): string {
    if (outcome.kind === 'saved') return ''
    if (outcome.kind === 'conflict') return 'node.toml changed on the node since this page read it; it has been read again. Check and save again.'
    if (outcome.kind === 'refused') return [...outcome.general, ...Object.values(outcome.fields).flat()].join(' ') || outcome.message
    return outcome.message
  }

  async function saveDeclaredModels() {
    if (!save || !modelsValid || modelsBusy || !modelsDirty) return
    modelsBusy = true
    modelsError = ''
    modelsSaved = ''
    const outcome = await save(modelEdits, [])
    modelsBusy = false
    if (outcome.kind === 'saved') {
      // The node asks the harness again as the save lands; the pickers
      // follow when it answers, and Settings says so if it cannot.
      modelsSaved = outcome.result.restart_required
        ? 'Saved to node.toml; the rest applies once the node restarts.'
        : 'Saved to node.toml; the pickers follow once the harness answers.'
      void loadCatalogue()
    } else {
      modelsError = said(outcome)
    }
  }

  // The provider's own keys: where it is reached and with what.
  const ENDPOINT = ['upstream', 'shape', 'credential', 'login', 'price.input_per_mtok', 'price.output_per_mtok']
  const endpoint = $derived(
    context ? ENDPOINT.map((name) => fieldFor(context, ['providers', p.name, ...name.split('.')])).filter((f): f is Field => f !== null) : [],
  )
  let endpointDrafts = $state<Record<string, Draft>>({})
  let endpointErrors = $state<Record<string, string[]>>({})
  let endpointNote = $state('')
  let endpointSaved = $state(false)
  let endpointBusy = $state(false)
  let endpointClashes = $state<Clash[]>([])
  // node.toml read again (this card's save, another card's, a conflict):
  // the drafts are carried onto it key by key, and a key the node changed
  // under one is named before it can be saved over.
  let endpointSeen: Field[] = []
  $effect(() => {
    const now = endpoint
    untrack(() => {
      if (endpointSeen.length && Object.keys(endpointDrafts).length) {
        const carried = rebase(endpointSeen, now, endpointDrafts)
        endpointDrafts = carried.drafts
        const kept = endpointClashes.filter((c) => !carried.clashes.some((n) => n.key === c.key))
        endpointClashes = [...kept, ...carried.clashes]
      }
      endpointSeen = now
    })
  })
  function endpointTheirs() {
    for (const clash of endpointClashes) delete endpointDrafts[clash.key]
    endpointClashes = []
  }
  const endpointPlan = $derived(sectionOps(endpoint, endpointDrafts))
  const endpointDirty = $derived(endpointPlan.ops.length + Object.keys(endpointPlan.errors).length > 0)

  async function saveEndpoint() {
    if (!save || !context || endpointBusy || endpointClashes.length || !endpointPlan.ops.length || Object.keys(endpointPlan.errors).length) return
    endpointBusy = true
    endpointNote = ''
    endpointErrors = {}
    const keys = endpoint.map((f) => f.key)
    const ops = [...declareOps(context, p.name, endpointPlan.ops.map((o) => ('key' in o ? o.key : ''))), ...endpointPlan.ops]
    const outcome = await save(ops, keys)
    endpointBusy = false
    endpointSaved = outcome.kind === 'saved'
    if (outcome.kind === 'saved') {
      endpointDrafts = {}
      endpointNote = outcome.result.restart_required ? 'Saved; the node uses it once it restarts.' : 'Saved.'
    } else if (outcome.kind === 'refused') {
      endpointErrors = outcome.fields
      endpointNote = outcome.general.join(' ') || 'Refused: see the keys marked.'
    } else {
      endpointNote = said(outcome)
    }
  }

  const isSelf = $derived(nodeId === store.node?.id)
  const nodeName = $derived(nodeDisplayName(store.nodes, nodeId))
  const mayClaimBrowser = $derived(isSelf && !managedLocal && browserCanClaimNode())
  const meshed = $derived(store.nodes.length > 1)
  const shownState = $derived(justResult && (p.state === 'disconnected' || again !== null) ? 'pending' : p.state)
  const shownUrl = $derived(p.url ?? justResult?.url ?? null)
  const completion = $derived(p.completion ?? justResult?.completion ?? null)
  const completionNote = $derived(p.completion_note ?? justResult?.completion_note ?? null)
  const deviceCode = $derived(p.device_code ?? justResult?.device_code ?? null)
  const channelChoices = $derived.by(() => {
    const open = store.channels.filter((channel) => !channel.archived)
    const member = open.filter((channel) => channel.nodes.includes(nodeId))
    return member.length ? member : open
  })
  const picked = $derived(
    chosen ??
      providerChannelSeed({
        existing: p.channels,
        nodeDefault: store.nodes.find((node) => node.id === nodeId)?.default_channel,
        channels: store.channels,
        nodeId,
      }),
  )

  $effect(() => {
    if (p.state === 'connected' || p.state === 'failed') justResult = null
  })
  // Signed in again: its row is connected once more, and nothing is pending.
  $effect(() => {
    if (again === null || p.state === 'pending') return
    const row = held.find((signIn) => signIn.credential === again)
    if (!row || row.state === 'connected' || p.state === 'failed') {
      again = null
      justResult = null
    }
  })

  onMount(() => {
    void desktopManagedLocal().then((value) => {
      managedLocal = value
    })
    void loadCatalogue()
  })

  async function act(f: () => Promise<unknown>) {
    busy = true
    error = ''
    try {
      await f()
    } catch (caught) {
      error = caught instanceof Error ? caught.message : String(caught)
    } finally {
      busy = false
    }
  }

  const peerName = (id: string) => nodeDisplayName(store.nodes, id)

  const held = $derived(signIns(p))
  const takeover = $derived(isSelf && held.length ? takesOver(p, picked) : null)

  // A sign-in takes over only the channels it is made for, so starting one
  // asks nothing: the note beside Connect says which it takes over.
  function connect() {
    return act(async () => {
      justResult = await api.nodeConnectProvider(nodeId, p.name, picked, managedLocal || sameHostBrowser, shareSignIn)
      adding = false
    })
  }

  // The login for that very sign-in: its channels and sharing are the node's
  // to keep, and what it signs in to replaces the tokens in place. On a peer
  // it runs there and is finished by pasting the code; this browser never
  // claims the peer's callback.
  function startSignInAgain(signIn: ProviderSignIn, confirmed = false) {
    const text = isSelf && !confirmed ? signInAgainTakesOver(signIn, nodeId, nodeName, peerName) : null
    confirmingAgain = text ? { signIn, text } : null
    if (text) return
    return act(async () => {
      const local = isSelf && (managedLocal || sameHostBrowser)
      justResult = await api.nodeConnectProvider(nodeId, p.name, signIn.bound, local, true, signIn.credential)
      again = signIn.credential
    })
  }

  // Seeded with the channels no sign-in serves yet: what a second sign-in
  // is usually for.
  function startAdding() {
    const served = new Set(held.flatMap((signIn) => signIn.channels))
    chosen = channelChoices.map((channel) => channel.name).filter((name) => !served.has(name))
    adding = true
  }

  function cancelAdding() {
    chosen = null
    adding = false
  }

  function editChannels(signIn: ProviderSignIn) {
    chosen = [...signIn.bound]
    editing = signIn.credential
  }

  function cancelChannels() {
    chosen = null
    editing = null
  }

  function saveChannels() {
    const signIn = editing ?? ''
    return act(async () => {
      await api.setProviderChannels(p.name, picked, signIn)
      chosen = null
      editing = null
    })
  }

  function openAgain() {
    if (!shownUrl) return
    let reserved
    try {
      reserved = prepareExternalOpen()
    } catch (caught) {
      error = caught instanceof Error ? caught.message : String(caught)
      return
    }
    return act(() => openExternal(shownUrl, reserved))
  }

  function paste() {
    const completionText = code.trim()
    if (!completionText) return
    return act(async () => {
      await api.nodeProviderCode(nodeId, p.name, completionText)
      code = ''
    })
  }

  function saveKey() {
    const key = apiKey.trim()
    if (!key) return
    return act(async () => {
      await api.setProviderKey(p.name, key, picked)
      apiKey = ''
      chosen = null
    })
  }

  // Go ahead with what the operator was shown. If what it would take has
  // changed since (a fresher listing), the new text is what they confirm
  // instead.
  function goAhead() {
    if (!confirming) return
    const { signIn, text } = confirming
    const now = held.find((other) => other.credential === signIn.credential) ?? signIn
    const again = disconnectLoses(p, now, peerName, where)
    if (again !== null && again !== text) {
      confirming = { signIn: now, text: again }
      return
    }
    return disconnect(now, true)
  }

  /** The node a sign-in is removed from, as the confirmation names it. */
  const where = $derived(isSelf ? 'this node' : nodeName)

  // Without a sign-in, this cancels the one in progress. A peer's is
  // removed there on your word, confirmed here like this node's own.
  function disconnect(signIn: ProviderSignIn | null, confirmed = false) {
    const text = signIn && !confirmed ? disconnectLoses(p, signIn, peerName, where) : null
    confirming = text && signIn ? { signIn, text } : null
    if (text) return
    return act(async () => {
      await api.nodeDisconnectProvider(nodeId, p.name, confirmed, signIn?.credential ?? '')
      justResult = null
    })
  }

  function expiry(expiresMs: number | null): string {
    if (!expiresMs) return ''
    const left = expiresMs - clock.now
    return left <= 0 ? 'expired' : `refreshes in ${formatDuration(left)}`
  }
</script>

{#snippet listedBlock(list: CatalogueList | null, channels: string, signIn: string)}
  {@const shown = list?.models ?? []}
  <details class="declared" open={shown.length > 0 && shown.length <= 6}>
    <summary
      >Listed by {providerLabel(p.name)}{#if channels}{' for '}{channels}{/if} · {shown.length}{#if list?.fetched_ms}{' · '}{formatAge(list.fetched_ms, clock.now)} ago{/if}</summary
    >
    <div class="models">
      {#if list?.error}
        <div class="listfail" role="alert">
          <small>Listing failed {list.error_ms ? `${formatAge(list.error_ms, clock.now)} ago` : ''}: {list.error}{list.fetched_ms ? ' · the last list stands' : ' · only the models below are offered'}</small>
        </div>
      {/if}
      {#if shown.length}
        <div class="drow mhead" aria-hidden="true"><span>Model id</span><span>Name</span><span>Context</span><span>Efforts</span></div>
        {#each shown as d (d.id)}
          <div class="drow">
            <code>{d.id}</code>
            <span>{d.name || d.id}{#if d.retires_at}<span class="dep" title="deprecated{d.deprecated_at ? ` since ${d.deprecated_at.slice(0, 10)}` : ''}">retires {d.retires_at.slice(0, 10)}</span>{/if}</span>
            <span>{d.context ? formatTokens(d.context) : 'not said'}</span>
            <span>{d.embedding ? 'embeds, for search' : d.efforts?.length ? d.efforts.map((e) => (e === d.default_effort ? `${e}*` : e)).join(' ') : ''}</span>
          </div>
        {/each}
      {:else if !list?.fetched_ms}
        <div class="empty">Not listed yet: the declared models below are offered until it is.</div>
      {/if}
      <div class="model-acts">
        <button class="lnk" type="button" onclick={() => listAgain(signIn)} disabled={listing}>{listing && listingFor === signIn ? 'Listing…' : 'List again'}</button>
        {#if listError && listingFor === signIn}<small class="bad">{listError}</small>{/if}
      </div>
    </div>
  </details>
{/snippet}


{#snippet signInOptions()}
  {#if channelChoices.length > 1}
    <ChannelChoice
      legend="Channels this sign-in serves"
      choices={channelChoices}
      selected={picked}
      onchange={(next) => (chosen = next)}
      disabled={busy}
    />
  {/if}
  {#if mayClaimBrowser}
    <label class="local-choice">
      <input type="checkbox" bind:checked={sameHostBrowser} />
      This browser is physically on the serving node; use its local callback
    </label>
  {/if}
  {#if meshed}
    <label class="local-choice">
      <input type="checkbox" bind:checked={shareSignIn} />
      Share this sign-in with every node in its channels
    </label>
  {/if}
{/snippet}

<div
  class="prov on-s2 tone-{p.state === 'failed' ? 'crit' : shownState === 'pending' ? 'wait' : shownState === 'disconnected' ? 'dim' : 'ok'}"
>
  <span class="pbar" aria-hidden="true"></span>
  <!-- What kind of connection this is; the state is the chip beside it. -->
  <span class="pnm">
    {providerLabel(p.name)}
    <small
      >{#if held.length}{held[0].kind === 'oauth' ? 'subscription' : held[0].no_key ? 'no key' : 'api key'}{:else if shownState === 'pending'}waiting on you{:else}{p.can_login
          ? 'subscription'
          : 'api key'}{/if}</small
    >
  </span>
  <span class="pst">
    {#if !isSelf}
      <span class="scope">Remote node {nodeName}: commands are sealed to it. Its provider credential stays there and this browser cannot claim its local callback.</span>
    {/if}
    {#if held.length}
      <!-- One row per sign-in: each serves its own channels, with its own account. -->
      {#each held as signIn (signIn.credential)}
        <span class="signin">
          <span class="l"
            ><span class="chip" class:bad={signIn.state !== 'connected'}>{signIn.state !== 'connected' ? 'sign in again' : 'connected'}</span>{#if signIn.identity}{' · '}{signIn.identity}{/if}{' · '}{signIn.channels.length ? signIn.channels.join(', ') : 'no channel'}{#if isSelf && editable && editing === null}{' · '}<button class="lnk" onclick={() => editChannels(signIn)} disabled={busy}>edit channels</button>{/if}{' · '}<button
                class="lnk d"
                onclick={() => disconnect(signIn)}
                disabled={busy}>{isSelf ? 'Disconnect' : `Disconnect on ${nodeName}`}</button
              ></span
          >
          {#if shownState !== 'pending'}
            {@const action = signInAgain(p, signIn, isSelf, nodeName)}
            {#if action?.kind === 'elsewhere'}
              <span class="l off">{action.text}</span>
            {:else if action}
              <span class="actions"
                ><button class="btn p" onclick={() => startSignInAgain(signIn)} disabled={busy || confirmingAgain !== null}
                  >{action.label}</button
                ></span
              >
            {/if}
          {/if}
          {#if signIn.bound.some((channel) => !signIn.channels.includes(channel))}
            <span class="l off">A copy shared from another node; a sign-in made here serves {signIn.bound.filter((channel) => !signIn.channels.includes(channel)).join(', ')}.</span>
          {/if}
          {#if signIn.error}<span class="l bad">{signIn.error}</span>{/if}
          {#if signIn.kind === 'oauth' && expiry(signIn.expires_ms)}<span class="meta">{expiry(signIn.expires_ms)}</span>{/if}
          {#if signIn.kind === 'oauth'}
            {#each renewalLines(signIn, peerName) as line, i (i)}<span class="meta">{line}</span>{/each}
          {/if}
          {#if editing === signIn.credential}
            <ChannelChoice
              legend="Channels this sign-in serves"
              choices={channelChoices}
              selected={picked}
              onchange={(next) => (chosen = next)}
              disabled={busy}
            />
            {#if signIn.bound.some((channel) => !picked.includes(channel)) && store.nodes.length > 1}
              <span class="l off">Peers that already hold this sign-in keep it for channels you remove.</span>
            {/if}
            {#if held.some((other) => other !== signIn && other.channels.some((channel) => picked.includes(channel) && !signIn.bound.includes(channel)))}
              <span class="l off">A channel another sign-in serves moves to this one.</span>
            {/if}
            <span class="actions">
              <button class="btn p" onclick={saveChannels} disabled={busy || picked.length === 0}>{busy ? 'Saving…' : 'Save channels'}</button>
              <button class="lnk" onclick={cancelChannels} disabled={busy}>Cancel</button>
            </span>
          {/if}
        </span>
      {/each}
      {#if isSelf && p.can_login && shownState !== 'pending'}
        {#if adding}
          {@render signInOptions()}
          {#if takeover}<span class="l off">{takeover}</span>{/if}
          <span class="actions">
            <button class="btn p" onclick={() => connect()} disabled={busy || picked.length === 0}>Sign in</button>
            <button class="lnk" onclick={cancelAdding} disabled={busy}>Cancel</button>
          </span>
        {:else if editing === null}
          <span><button class="lnk" onclick={startAdding} disabled={busy}>Sign in for other channels</button></span>
          <span class="l off">Each channel can use its own {providerLabel(p.name)} account: a sign-in serves only the channels it is made for.</span>
        {/if}
      {/if}
      {#if config}
        <span class="meta">
          {#if p.kind === 'oauth'}
            Renews automatically
          {:else}
            {config.shape}-compatible · <code>{config.upstream}</code>
          {/if}
        </span>
        {#if listed?.discover}
          {#if perSignIn.length}
            {#each perSignIn as [credential, own] (credential)}
              {@render listedBlock(own.catalogue, `${own.channels.length ? own.channels.join(', ') : 'no channel'}`, credential)}
            {/each}
          {:else}
            {@render listedBlock(listed.catalogue, '', '')}
          {/if}
        {/if}
        <!-- Unsaved edits, or a save's result, keep it open: Save models is inside. -->
        <details class="declared" open={modelsDirty || !!modelsSaved || !!modelsError || (models.length > 0 && models.length <= 4)}>
          <summary>{discovered ? 'Overrides and models not listed' : 'Declared models'} · {models.length}</summary>
          <div class="models">
            {#if discovered}
              <small class="note">An entry with a listed model's id changes only what it sets; another id adds a model; Hide leaves one out of the picker.</small>
            {:else if defaulted && models.length}
              <small class="note">Built-in defaults. Editing saves your own list to node.toml.</small>
            {/if}
            {#if models.length}
              <div class="mrow mhead" aria-hidden="true">
                <span>Model id</span><span>Name</span><span>Context</span><span>Parallel</span><span>Effort</span><span>Hide</span><span></span>
              </div>
              {#each models as m, i (i)}
                {@const efforts = effortsOf(m.id.trim())}
                <div class="mrow">
                  <input class="input mono" bind:value={m.id} placeholder="the provider's model id" aria-label="Model id" disabled={!editable} spellcheck="false" />
                  <input class="input" bind:value={m.name} placeholder="shown in the picker" aria-label="Model name" disabled={!editable} spellcheck="false" />
                  <input class="input mono" type="number" min="0" bind:value={m.context} placeholder="default" aria-label="Context tokens" disabled={!editable} />
                  <input class="ck" type="checkbox" checked={m.parallel_tools !== false} onchange={(e) => (m.parallel_tools = e.currentTarget.checked)} aria-label="Parallel tool calls" disabled={!editable} />
                  <select class="select" bind:value={m.reasoning_effort} aria-label="Reasoning effort" disabled={!editable}>
                    <option value="">default</option>
                    {#each efforts.length ? efforts : REASONING_EFFORTS as effort (effort)}<option value={effort}>{effort}</option>{/each}
                  </select>
                  <input class="ck" type="checkbox" bind:checked={m.hidden} aria-label="Hide from the picker" disabled={!editable} />
                  <button class="lnk" type="button" onclick={() => removeModel(i)} disabled={!editable} aria-label={`Remove ${m.id || 'model'}`}>Remove</button>
                </div>
              {/each}
            {:else if !discovered}
              <div class="empty">No models: this provider offers none.</div>
            {/if}
            {#if editable && save}
              <div class="model-acts">
                <button class="lnk" type="button" onclick={addModel} disabled={modelsBusy}>{discovered ? '+ Override or add a model' : '+ Add model'}</button>
                {#if modelsDirty}
                  <button class="btn p" type="button" onclick={saveDeclaredModels} disabled={!modelsValid || modelsBusy}>
                    {modelsBusy ? 'Saving…' : 'Save models'}
                  </button>
                {/if}
                {#if modelsDirty && !modelsValid}<small class="bad">Every model needs an id, and each id once.</small>
                {:else if modelsSaved}<small class="ok">{modelsSaved}</small>
                {:else if modelsError}<small class="bad">{modelsError}</small>{/if}
              </div>
            {/if}
          </div>
        </details>
        {#if endpoint.length && editable && save}
          <details class="declared" open={endpointDirty || !!endpointNote}>
            <summary>Endpoint · <code>[providers.{p.name}]</code></summary>
            {#if endpointClashes.length}
              <div class="clash" role="alert">
                <b>Changed on the node too</b>
                {#each endpointClashes as clash (clash.key)}
                  <small><code>{clash.key}</code>: now {shown(clash.theirs)} on the node; saving writes {shown(clash.yours.reset ? undefined : clash.yours.v)}.</small>
                {/each}
                <span class="model-acts">
                  <button class="btn" type="button" onclick={() => (endpointClashes = [])}>Keep mine</button>
                  <button class="lnk" type="button" onclick={endpointTheirs}>Use theirs</button>
                </span>
              </div>
            {/if}
            <div class="endpoint">
              {#each endpoint as field (field.key)}
                <ConfigField
                  {field}
                  draft={endpointDrafts[field.key]}
                  errors={endpointErrors[field.key] ?? []}
                  disabled={endpointBusy}
                  onchange={(d) => {
                    if (d) endpointDrafts[field.key] = d
                    else delete endpointDrafts[field.key]
                  }}
                />
              {/each}
            </div>
            <div class="model-acts">
              {#if endpointDirty}
                <button class="btn p" type="button" onclick={saveEndpoint} disabled={endpointBusy || endpointClashes.length > 0 || Object.keys(endpointPlan.errors).length > 0}>
                  {endpointBusy ? 'Saving…' : 'Save endpoint'}
                </button>
                <button class="lnk" type="button" onclick={() => ((endpointDrafts = {}), (endpointClashes = []))} disabled={endpointBusy}>Discard</button>
              {/if}
              {#if endpointNote}<small class={endpointSaved ? 'ok' : 'bad'} role="status">{endpointNote}</small>{/if}
            </div>
          </details>
        {/if}
      {/if}
    {/if}
    {#if shownState === 'pending'}
      {#if shownUrl}
        <span class="l warn"><span class="chip warn">connect</span> · {completionInstruction(completion)}</span>
        {#if completionNote}<span class="l off">{completionNote}</span>{/if}
        {#if completion === 'device_code' && deviceCode}
          <span class="l">Enter code <code>{deviceCode}</code> at the provider page.</span>
        {/if}
        <span class="actions">
          <button class="lnk" onclick={openAgain} disabled={busy}>Open sign-in</button>
          <button class="lnk d" onclick={() => disconnect(null)} disabled={busy}>Cancel</button>
        </span>
        {#if completion === 'local_callback'}
          <details class="alternate">
            <summary>Paste the redirect instead</summary>
            <span class="paste">
              <input class="input mono"
                aria-label="Redirect URL or code"
                placeholder="redirect URL or code"
                bind:value={code}
                onkeydown={(event) => event.key === 'Enter' && paste()}
              />
              <button class="btn p" onclick={paste} disabled={busy || !code.trim()}>Paste back</button>
            </span>
          </details>
        {:else if completion !== 'device_code'}
          <span class="paste">
            <input class="input mono"
              aria-label="Redirect URL or code"
              placeholder="redirect URL or code"
              bind:value={code}
              onkeydown={(event) => event.key === 'Enter' && paste()}
            />
            <button class="btn p" onclick={paste} disabled={busy || !code.trim()}>Paste back</button>
          </span>
        {/if}
      {:else}
        <span class="l warn"><span class="chip warn">connect</span> · This sign-in belongs to your connection to that node.</span>
        <span><button class="lnk" onclick={() => connect()} disabled={busy}>Resume sign-in</button></span>
      {/if}
    {:else if !held.length}
      <span class="l off" class:bad={p.state === 'failed'}
        ><span class="chip" class:off={p.state !== 'failed'} class:bad={p.state === 'failed'}>{p.state === 'failed' ? 'failed' : 'disconnected'}</span>{#if p.error}{' · '}{p.error}{/if}</span
      >
      {#if p.can_login}
        {@render signInOptions()}
        <span><button class="lnk" onclick={() => connect()} disabled={busy || picked.length === 0}>{p.state === 'failed' ? 'Try again' : 'Connect'}</button></span>
      {:else if isSelf}
        {#if channelChoices.length > 1}
          <ChannelChoice
            legend="Channels this key serves"
            choices={channelChoices}
            selected={picked}
            onchange={(next) => (chosen = next)}
            disabled={busy}
          />
        {/if}
        <span class="paste">
          <input class="input mono"
            type="password"
            autocomplete="off"
            aria-label={`API key for ${providerLabel(p.name)}`}
            placeholder={p.state === 'failed' ? 'a new API key' : 'API key'}
            bind:value={apiKey}
            onkeydown={(event) => event.key === 'Enter' && saveKey()}
            disabled={busy}
          />
          <button class="btn p" onclick={saveKey} disabled={busy || !apiKey.trim() || picked.length === 0}
            >{busy ? 'Saving…' : 'Save key'}</button
          >
        </span>
      {:else}
        <span>Add the key while managing {nodeName}; it never crosses the mesh to this browser.</span>
      {/if}
    {/if}
    {#if confirmingAgain}
      <span class="confirm" role="alert">
        <span class="l warn">{confirmingAgain.text}</span>
        <span class="actions">
          <button class="btn p" onclick={() => confirmingAgain && startSignInAgain(confirmingAgain.signIn, true)} disabled={busy}>Sign in again</button>
          <button class="lnk" onclick={() => (confirmingAgain = null)} disabled={busy}>Cancel</button>
        </span>
      </span>
    {/if}
    {#if confirming}
      <span class="confirm" role="alert">
        <span class="l warn">{confirming.text}</span>
        <span class="actions">
          <button class="btn d" onclick={goAhead} disabled={busy}>Disconnect anyway</button>
          <button class="lnk" onclick={() => (confirming = null)} disabled={busy}>Cancel</button>
        </span>
      </span>
    {/if}
    {#if error}<span class="l bad" role="alert">{error}</span>{/if}
  </span>
</div>

<style>
  .prov {
    --tone-ground: var(--s2);
    display: grid;
    grid-template-columns: 0 140px minmax(0, 1fr);
    gap: 0 14px;
    border-radius: 4px;
    padding: 10px 14px 10px 0;
    overflow: hidden;
  }
  .pnm {
    font-weight: 600;
    min-width: 0;
  }
  .pnm small {
    display: block;
    font: 12px var(--sans);
    color: var(--dim);
    font-weight: 400;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .scope {
    color: var(--dim);
    font: 12px var(--sans);
    white-space: normal;
  }
  .pst {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font: 13px var(--sans);
    color: var(--ink2);
    min-width: 0;
  }
  .pst > span {
    white-space: normal;
  }
  .pst .l.warn {
    color: var(--wait);
  }
  .pst .l.off {
    color: var(--dim);
  }
  .pst .l.bad {
    color: var(--crit);
  }
  .signin {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .confirm {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .actions,
  .paste {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .paste .input {
    flex: 1;
    min-width: 12rem;
  }
  .alternate {
    color: var(--dim);
  }
  .alternate summary {
    cursor: pointer;
    width: fit-content;
  }
  .alternate .paste {
    margin-top: 7px;
  }
  .local-choice {
    display: flex;
    align-items: center;
    gap: 7px;
    color: var(--dim);
    width: fit-content;
  }
  .meta {
    color: var(--ink2);
  }
  .declared {
    border-top: 1px solid var(--rule);
    margin-top: 2px;
    padding-top: 8px;
  }
  .declared > summary {
    cursor: pointer;
    font: 500 12.5px var(--sans);
    color: var(--ink2);
    list-style: none;
    display: flex;
    align-items: center;
    gap: 6px;
    width: fit-content;
  }
  .declared > summary::-webkit-details-marker {
    display: none;
  }
  .declared > summary::before {
    content: '▸';
    font-size: 10px;
    color: var(--dim);
  }
  .declared[open] > summary::before {
    content: '▾';
  }
  .models {
    display: grid;
    gap: 0.3rem;
    margin-top: 8px;
  }
  .mrow {
    display: grid;
    /* Narrow enough to fit beside the Nodes section index at 1280px. Every
       column is sized alike in the header and the rows, each its own grid,
       so they line up. */
    grid-template-columns: minmax(6rem, 2fr) minmax(6rem, 2fr) 5.5rem 4.5rem 6rem 3.5rem 4rem;
    gap: 0.4rem;
    align-items: center;
  }
  .drow {
    display: grid;
    grid-template-columns: minmax(9rem, 2fr) minmax(7rem, 2fr) 5rem minmax(6rem, 1.5fr);
    gap: 0.4rem;
    align-items: baseline;
    overflow-wrap: anywhere;
  }
  .drow.mhead {
    font-size: 0.8em;
    opacity: 0.7;
  }
  .dep {
    margin-left: 6px;
    font-size: 0.8em;
    color: var(--wait);
  }
  .listfail small,
  .note {
    color: var(--ink2);
  }
  .listfail small {
    color: var(--crit);
  }
  .mrow.mhead {
    font-size: 0.8em;
    opacity: 0.7;
  }
  .mrow .ck {
    justify-self: start;
  }
  .clash {
    display: grid;
    gap: 4px;
    margin-top: 6px;
    padding: 6px 10px;
    background: var(--wash-wait);
    box-shadow: inset 3px 0 0 var(--wait);
    overflow-wrap: anywhere;
  }
  .endpoint {
    display: grid;
    gap: 8px;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 240px), 1fr));
    margin-top: 6px;
  }
  .model-acts {
    display: flex;
    align-items: center;
    gap: 10px 14px;
    flex-wrap: wrap;
    margin-top: 2px;
  }
  .model-acts .ok {
    color: var(--ok);
  }
  .model-acts .bad {
    color: var(--crit);
  }
  @media (max-width: 700px) {
    .prov {
      grid-template-columns: 3px minmax(0, 1fr);
      gap: 4px 12px;
    }
    .pst {
      grid-column: 2;
    }
    .paste .input {
      flex-basis: 100%;
      min-width: 0;
      font-size: 16px;
    }
    .mrow {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    }
    .mrow .input,
    .mrow .select {
      min-width: 0;
    }
    .mrow.mhead,
    .drow.mhead {
      display: none;
    }
    .drow {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    }
  }
</style>
