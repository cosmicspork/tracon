<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  import { onMount, type Component } from 'svelte'
  import { ApiError } from '../../lib/api'
  import {
    behindNodes,
    changeSummary,
    foldRollouts,
    newerShipped,
    policyAdmin,
    retryable,
    ruleChanges,
    targetLabel,
    tomlVersion,
    type PolicyNode,
    type PolicyRollout,
    type PolicyStatus,
  } from '../../lib/policy-admin'
  import { store } from '../../lib/store.svelte'
  import Name from '../Name.svelte'
  import { generatedName, nodeDisplayName } from '../../lib/names'

  let { onapplied }: { onapplied?: () => Promise<void> } = $props()

  let status = $state<PolicyStatus | null>(null)
  let loading = $state(true)
  let busy = $state(false)
  let retrying = $state<string | null>(null)
  let pushing = $state(false)
  let notice = $state('')
  let error = $state('')
  let setupConfirmed = $state(false)
  let showDetails = $state(false)
  let showOlder = $state(false)

  /** The preview panel: what it started from (the shipped bundle, or the
      installed one for a plain edit), the text shown, and which view. */
  let panel = $state<{ from: 'shipped' | 'installed'; start: string } | null>(null)
  let draft = $state('')
  let view = $state<'diff' | 'file'>('diff')
  /** Shown after this card installed or pushed, until every node runs it. */
  let meshShown = $state(false)

  /** CodeMirror is loaded only once a preview or a node's diff is opened. */
  let PolicyEditor = $state<Component<{
    original: string
    text: string
    mode?: 'diff' | 'file'
    readonly?: boolean
    label: string
    onchange?: (text: string) => void
  }> | null>(null)
  async function editor() {
    PolicyEditor ??= (await import('./PolicyEditor.svelte')).default
  }

  /** Each peer's installed bundle, read through it for its diff. */
  let peerBundles = $state<Record<string, { toml: string; version: number } | { error: string } | 'loading'>>({})
  let peerOpen = $state<Record<string, boolean>>({})

  const local = $derived(store.node?.loopback === true)
  /** Any node that holds the operator key signs, for an administrator here
      or from afar (a passkey confirms the one request from afar). */
  const canSign = $derived(status?.signing_key_present === true)
  /** Where else the operator key is held, to say where to sign when not here. */
  const elsewhere = $derived((status?.key_holders ?? []).filter((h) => !h.is_self))
  const holderNames = $derived((status?.key_holders ?? []).map((h) => nodeDisplayName(store.nodes, h.node_id)).join(', '))
  const signOn = $derived(
    elsewhere.length ? `Sign on ${elsewhere.map((h) => nodeDisplayName(store.nodes, h.node_id)).join(' or ')}, which ${elsewhere.length === 1 ? 'holds' : 'hold'} the operator key.` : 'No node is known to hold the operator key.',
  )
  const newer = $derived(status ? newerShipped(status) : null)
  const installed = $derived(status?.installed ?? null)
  const installedText = $derived(installed?.toml ?? '')
  const shippedSummary = $derived(status?.shipped && installed ? changeSummary(installedText, status.shipped.toml) : '')
  const draftVersion = $derived(tomlVersion(draft))
  const edited = $derived(panel !== null && draft !== panel.start)
  const changes = $derived(panel ? ruleChanges(installedText, draft) : null)
  const unchanged = $derived(panel !== null && draft === installedText)

  const nodes = $derived(status?.nodes ?? [])
  const peers = $derived(nodes.filter((node) => !node.is_self))
  const behind = $derived(behindNodes(nodes))
  /** What the nodes behind run, in a few words: one version when they agree. */
  const behindRun = $derived.by(() => {
    const versions = new Set(behind.map((node) => versionOf(node)))
    const [only] = [...versions]
    return versions.size === 1 && only != null ? `v${only}` : 'another policy'
  })
  const offMesh = $derived(peers.some((node) => node.standing !== 'applied'))
  const folded = $derived(foldRollouts(status?.rollouts ?? []))

  function versionOf(node: PolicyNode): number | null {
    const read = peerBundles[node.node_id]
    if (read && typeof read === 'object' && 'version' in read) return read.version
    return node.version
  }

  function installedHash(value: PolicyStatus | null) {
    return value?.installed?.bundle_sha256 ?? null
  }

  async function refresh(): Promise<boolean> {
    loading = status === null
    error = ''
    try {
      status = await policyAdmin.status()
      return true
    } catch (e) {
      status = null
      error = message(e)
      return false
    } finally {
      loading = false
    }
  }

  async function refreshAfterLocalMutation(success: string) {
    const refreshed = await refresh()
    const related = await Promise.allSettled([store.refetch(), onapplied?.() ?? Promise.resolve()])
    const relatedErrors = related
      .filter((result): result is PromiseRejectedResult => result.status === 'rejected')
      .map((result) => message(result.reason))
    notice = refreshed ? success : `${success} The policy-status refresh failed, so installed and running state are not displayed.`
    if (relatedErrors.length) {
      error = [error, `Related views could not be refreshed: ${relatedErrors.join('; ')}`].filter(Boolean).join(' ')
    }
  }

  /** Open the preview: the shipped bundle against the installed one, or,
      with no newer shipped, the installed text to edit. Nothing is signed. */
  async function openPanel(from: 'shipped' | 'installed') {
    if (!status) return
    const start = from === 'shipped' && status.shipped ? status.shipped.toml : installedText
    panel = { from, start }
    draft = start
    view = from === 'shipped' ? 'diff' : 'file'
    notice = ''
    error = ''
    await editor()
  }

  function closePanel() {
    panel = null
    draft = ''
  }

  /** Sign exactly the text shown and install it here: one request, one
      passkey from afar. */
  async function sign() {
    if (!status || !panel) return
    const toml = draft
    busy = true
    notice = ''
    error = ''
    try {
      const result = await policyAdmin.apply(toml, installedHash(status))
      closePanel()
      meshShown = true
      await refreshAfterLocalMutation(`Signed and installed v${result.installed.policy.version} on this node.`)
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        const refreshed = await refresh()
        error = `${message(e)} The diff now shows the policy installed since; review it before signing.${refreshed ? '' : ' Current status could not be refreshed.'}`
      } else {
        error = message(e)
      }
    } finally {
      busy = false
    }
  }

  /** Send the installed bundle to every node behind. It is already signed and
      each receiver verifies it, so this asks for no passkey. */
  async function push() {
    const hash = installedHash(status)
    if (!hash) return
    const count = behind.length
    pushing = true
    notice = ''
    error = ''
    try {
      await policyAdmin.push(hash)
      meshShown = true
      const refreshed = await refresh()
      notice = `Sent v${installed?.policy.version} to ${count} node${count === 1 ? '' : 's'}. Each installs it once the signature verifies there.${refreshed ? '' : ' The status refresh failed.'}`
    } catch (e) {
      error = message(e)
      if (e instanceof ApiError && e.status === 409) await refresh()
    } finally {
      pushing = false
    }
  }

  async function togglePeer(node: PolicyNode) {
    const open = !peerOpen[node.node_id]
    peerOpen = { ...peerOpen, [node.node_id]: open }
    if (!open || (peerBundles[node.node_id] && peerBundles[node.node_id] !== 'loading' && !('error' in (peerBundles[node.node_id] as object)))) return
    peerBundles = { ...peerBundles, [node.node_id]: 'loading' }
    await editor()
    try {
      const theirs = await policyAdmin.peerStatus(node.node_id)
      peerBundles = {
        ...peerBundles,
        [node.node_id]: theirs.installed
          ? { toml: theirs.installed.toml, version: theirs.installed.policy.version }
          : { error: 'It has no signed policy installed.' },
      }
    } catch (e) {
      peerBundles = { ...peerBundles, [node.node_id]: { error: `Its policy could not be read: ${message(e)}` } }
    }
  }

  async function initialize() {
    busy = true
    notice = ''
    error = ''
    try {
      const initial = await policyAdmin.initialize()
      await refreshAfterLocalMutation(`Created the initial signed policy: v${initial.policy.version}.`)
    } catch (e) {
      error = message(e)
    } finally {
      busy = false
    }
  }

  async function retry(rollout: PolicyRollout) {
    retrying = rollout.id
    notice = ''
    error = ''
    try {
      await policyAdmin.retry(rollout.id)
      const refreshed = await refresh()
      notice = refreshed
        ? `Retried policy v${rollout.policy_version}. Sent is still not applied until a receiver confirms it.`
        : `Retried policy v${rollout.policy_version}. The status refresh failed; delivery is still not installation.`
    } catch (e) {
      error = message(e)
    } finally {
      retrying = null
    }
  }

  function when(ms: number | null) {
    return ms ? new Date(ms).toLocaleString() : '—'
  }

  function message(error: unknown) {
    return error instanceof Error ? error.message : String(error)
  }

  function pill(node: PolicyNode): { text: string; tone: 'ok' | 'wait' | 'dim' } {
    const v = versionOf(node)
    switch (node.standing) {
      case 'installed': return { text: `v${v ?? '?'} · installed`, tone: 'ok' }
      case 'applied': return { text: `v${v ?? '?'} · applied`, tone: 'ok' }
      case 'sending': return { text: 'sending…', tone: 'wait' }
      case 'unknown': return { text: 'not reported', tone: 'dim' }
      default: return { text: v != null ? `v${v}` : 'other bundle', tone: 'wait' }
    }
  }

  onMount(() => {
    void refresh()
  })
</script>

<Card title="Signed policy" note="The rules every node enforces. Signed with the operator key; each node checks the signature before it installs.">
  {#snippet actions()}
    <button class="lnk" onclick={() => refresh()} disabled={loading || busy}>Refresh</button>
  {/snippet}

  {#if loading}
    <p class="dim">Reading installed files and the running policy…</p>
  {:else if status}
    <div class="status-line" aria-label="Running policy">
      <span class="v">v{status.running.version} · {status.running.rule_count} rules</span>
      {#if status.running.trusted}
        <span class="pill ok">trusted · running</span>
      {:else}
        <span class="pill wait">untrusted · unmatched actions ask</span>
      {/if}
      <span class="meta">
        {#if status.installation}
          from {#if status.installation.source_node}{nodeDisplayName(store.nodes, status.installation.source_node)}{:else}unknown{/if} · {when(status.installation.applied_ms)}
        {:else if installed}
          no install record
        {/if}
        {#if status.key_holders} · key: {holderNames || 'no node known'}{/if}
      </span>
      <button class="lnk" aria-expanded={showDetails} onclick={() => (showDetails = !showDetails)}>Details</button>
    </div>
    {#if showDetails}
      <p class="details small">
        {#if installed}Bundle <Name id={installed.bundle_sha256} label="policy v{installed.policy.version}" /> · {/if}trust identity <code>{installed?.trust_identity ?? status.trust_identity ?? 'not configured'}</code>
        {#if installed}· {installed.policy.version === status.running.version ? 'running = installed' : `installed v${installed.policy.version}, running v${status.running.version}`}{/if}
      </p>
    {/if}

    {#if status.installed_error}
      <p class="bad" role="alert">Installed files fail verification: {status.installed_error}. Left untouched.</p>
    {:else if !installed}
      <details class="initialize">
        <summary>Initialize the shipped policy</summary>
        <div class="details-body">
          <p>Creates this node's first signing identity and installs the shipped policy. Existing keys and bundles are kept.</p>
          <label class="confirm"><input type="checkbox" bind:checked={setupConfirmed} /> I understand this creates a new local signing identity.</label>
          <button class="btn primary" onclick={initialize} disabled={busy || !setupConfirmed || !local}>{busy ? 'Initializing…' : 'Create initial signed policy'}</button>
          {#if !local}<p class="helper">Needs the node itself.</p>{/if}
        </div>
      </details>
    {:else}
      {#if newer !== null && !panel}
        <div class="banner" role="status">
          <p><b>v{newer} ships with this build.</b> <span class="dim">{shippedSummary}</span></p>
          <button class="btn primary" onclick={() => openPanel('shipped')}>Preview</button>
        </div>
      {/if}

      {#if panel}
        <section class="panel" aria-label="Policy preview">
          <div class="panel-head">
            <span class="title">v{installed.policy.version} → v{draftVersion ?? '?'}{edited ? ' (edited)' : ''}</span>
            <span class="tabs" role="tablist">
              <button role="tab" aria-selected={view === 'diff'} class:on={view === 'diff'} onclick={() => (view = 'diff')}>Diff</button>
              <button role="tab" aria-selected={view === 'file'} class:on={view === 'file'} onclick={() => (view = 'file')}>Edit</button>
            </span>
            <span class="spacer"></span>
            {#if edited}
              <button class="lnk" onclick={() => panel && (draft = panel.start)}>{panel.from === 'shipped' ? 'Reset to shipped' : 'Reset to installed'}</button>
            {/if}
            <button class="lnk" onclick={closePanel} disabled={busy}>Cancel</button>
          </div>
          {#if changes}
            <div class="changes" aria-label="Rule changes">
              {#each changes.added as id (id)}<span class="chg add">+ {id}</span>{/each}
              {#each changes.changed as id (id)}<span class="chg mod">~ {id}</span>{/each}
              {#each changes.removed as id (id)}<span class="chg del">− {id}</span>{/each}
              {#if !changes.added.length && !changes.changed.length && !changes.removed.length}<span class="small">No rule changes.</span>{/if}
            </div>
          {/if}
          {#if PolicyEditor}
            {#key view}
              <PolicyEditor
                original={installedText}
                text={draft}
                mode={view}
                readonly={busy}
                label={view === 'diff' ? `Policy v${draftVersion ?? ''} against installed v${installed.policy.version}` : 'Policy TOML'}
                onchange={(text) => (draft = text)}
              />
            {/key}
          {:else}
            <p class="dim">Loading the editor…</p>
          {/if}
          <div class="actions">
            <small>Against installed v{installed.policy.version}. Nothing is signed yet.</small>
            <span class="spacer"></span>
            {#if canSign}
              <button class="btn primary" onclick={sign} disabled={busy || unchanged || !draft.trim()}>
                {busy ? 'Signing…' : `Sign & install v${draftVersion ?? '?'}`}{#if !local && !busy}<span class="key"> · passkey</span>{/if}
              </button>
            {:else}
              <p class="helper">This node does not hold the operator key. {signOn}</p>
            {/if}
          </div>
        </section>
      {:else}
        <button class="lnk edit" onclick={() => openPanel('installed')}>Edit policy</button>
      {/if}

      {#if peers.length && (meshShown || offMesh)}
        <section class="mesh-state" aria-label="Policy on each node">
          <div class="banner" class:ok={!behind.length && !peers.some((n) => n.standing === 'sending')}>
            {#if behind.length}
              <p><b>{behind.length} node{behind.length === 1 ? '' : 's'} run{behind.length === 1 ? 's' : ''} {behindRun}.</b> <span class="dim">This node runs v{installed.policy.version}.</span></p>
              <button class="btn primary" onclick={push} disabled={pushing}>{pushing ? 'Pushing…' : `Push v${installed.policy.version} to ${behind.length} node${behind.length === 1 ? '' : 's'}`}</button>
            {:else if peers.some((n) => n.standing === 'sending')}
              <p><b>Sending v{installed.policy.version}.</b> <span class="dim">Applied shows once each node confirms.</span></p>
            {:else if peers.some((n) => n.standing === 'unknown')}
              <p><b>Some nodes have not said which policy they run.</b> <span class="dim">This node runs v{installed.policy.version}.</span></p>
            {:else}
              <p><b>Every node runs v{installed.policy.version}.</b></p>
            {/if}
          </div>
          <ul class="nodes">
            {#each nodes as node (node.node_id)}
              {@const p = pill(node)}
              {@const read = peerBundles[node.node_id]}
              <li>
                <span class="name">{node.is_self ? nodeDisplayName(store.nodes, node.node_id) : node.name || generatedName('node', node.node_id)}<small>{node.is_self ? 'this node' : node.app_version ?? (node.reachable ? '' : 'offline')}</small></span>
                {#if node.standing === 'behind'}
                  <button class="lnk" aria-expanded={!!peerOpen[node.node_id]} onclick={() => togglePeer(node)}>{peerOpen[node.node_id] ? 'Hide diff' : 'Diff'}</button>
                {:else}
                  <span></span>
                {/if}
                <span class="pill {p.tone}">{p.text}</span>
                {#if peerOpen[node.node_id]}
                  <div class="subpart">
                    {#if read === 'loading' || !read}
                      <p class="dim">Reading its policy…</p>
                    {:else if 'error' in read}
                      <p class="bad">{read.error}</p>
                    {:else if PolicyEditor}
                      <small>v{read.version} on {node.name || 'that node'} against v{installed.policy.version} here</small>
                      <PolicyEditor original={read.toml} text={installedText} readonly label="Policy on {node.name} against this node's" />
                    {/if}
                  </div>
                {/if}
              </li>
            {/each}
          </ul>
        </section>
      {/if}
    {/if}

    {#if status.rollouts.length}
      <details class="hist">
        <summary>Rollout history</summary>
        <div class="rollouts">
          {#each showOlder ? status.rollouts : folded.shown as rollout (rollout.id)}
            <article>
              <header>
                <div>
                  <strong>Policy <Name id={rollout.bundle_sha256} label="v{rollout.policy_version}" /></strong>
                  <small>from {nodeDisplayName(store.nodes, rollout.source_node)} · {when(rollout.created_ms)}</small>
                </div>
                {#if retryable(rollout)}
                  <button class="lnk" onclick={() => retry(rollout)} disabled={retrying === rollout.id}>
                    {retrying === rollout.id ? 'Retrying…' : 'Retry unconfirmed'}
                  </button>
                {/if}
              </header>
              <ul>
                {#each rollout.targets as target (target.node_id)}
                  {@const node = store.nodes.find((candidate) => candidate.id === target.node_id)}
                  <li class:applied={target.confirmation === 'applied'} class:rejected={target.confirmation === 'rejected'} class:superseded={target.confirmation === 'superseded'}>
                    <div>
                      <strong>{node?.name || generatedName('node', target.node_id)}</strong>
                      <small><Name kind="node" id={target.node_id} /> · attempts {target.attempts} · last sent {when(target.last_sent_ms)}</small>
                    </div>
                    <div class="receipt">
                      <span>{targetLabel(target)}</span>
                      {#if target.detail}<small>{target.detail}</small>{/if}
                      <small>{target.compatibility === 'receipt_capable' ? 'Sends receipts' : 'No receipt yet'}</small>
                    </div>
                  </li>
                {/each}
              </ul>
            </article>
          {/each}
          {#if folded.older.length}
            <button class="lnk fold" type="button" aria-expanded={showOlder} onclick={() => (showOlder = !showOlder)}>
              {showOlder ? 'Hide older rollouts' : `Show ${folded.older.length} older rollout${folded.older.length === 1 ? '' : 's'}`}
            </button>
          {/if}
        </div>
      </details>
    {/if}
  {/if}

  {#if notice}<p class="ok" role="status">{notice}</p>{/if}
  {#if error}<p class="bad" role="alert">{error}</p>{/if}
</Card>

<style>
  p { margin: 0; }
  .helper, small, .small { color: var(--ink2); line-height: 1.45; font-size: 12.5px; }
  .status-line { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 12px; }
  .status-line .v { font: 600 14px var(--sans); }
  .status-line .meta { color: var(--ink2); font-size: 12.5px; flex: 1 1 auto; min-width: 0; }
  .details code { overflow-wrap: anywhere; font-size: .8rem; }
  .pill { display: inline-block; border-radius: 999px; padding: 1px 9px; font: 500 11.5px/1.6 var(--mono); background: var(--s2); color: var(--ink2); white-space: nowrap; }
  .pill.ok { background: var(--wash-ok); color: var(--ok); }
  .pill.wait { background: var(--wash-wait, var(--s2)); color: var(--wait); }
  .banner { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; border-left: 3px solid var(--wait); background: var(--s2); border-radius: 4px; padding: .55rem .8rem; }
  .banner.ok { border-left-color: var(--ok); }
  .banner > p { flex: 1 1 20rem; }
  .panel { display: grid; gap: 10px; background: var(--s2); border-radius: 4px; padding: 12px 14px; }
  .panel-head { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 12px; }
  .panel-head .title { font: 600 14px var(--sans); }
  .tabs { display: inline-flex; border-radius: 4px; overflow: hidden; background: var(--s1); }
  .tabs button { border: 0; background: none; color: var(--ink2); padding: 4px 12px; font: 500 12.5px var(--sans); cursor: pointer; min-height: 30px; }
  .tabs button.on { background: var(--s3); color: var(--ink); }
  .spacer { flex: 1 1 auto; }
  .changes { display: flex; flex-wrap: wrap; gap: 6px; }
  .chg { font: 12px var(--mono); border-radius: 4px; padding: 1px 7px; background: var(--s1); }
  .chg.add { color: var(--ok); }
  .chg.mod { color: var(--wait); }
  .chg.del { color: var(--crit); }
  .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; }
  .actions .helper { flex: 1 1 18rem; text-align: right; }
  .key { opacity: .75; font-weight: 400; }
  .edit { justify-self: start; }
  .mesh-state { display: grid; gap: 8px; }
  .nodes { display: grid; gap: 4px; list-style: none; margin: 0; padding: 0; }
  .nodes li { display: grid; grid-template-columns: 1fr auto auto; align-items: center; gap: 4px 12px; padding: .4rem .6rem; border-radius: 4px; background: var(--s2); }
  .nodes .name { display: grid; font-weight: 600; }
  .nodes .name small { font-weight: 400; }
  .nodes .subpart { grid-column: 1 / -1; display: grid; gap: 6px; }
  .details-body { display: grid; gap: 12px; margin-top: 12px; }
  .details-body > .btn { justify-self: start; }
  details { border-radius: 4px; background: var(--s2); padding: 10px 14px; }
  summary { color: var(--acc); cursor: pointer; font-weight: 600; }
  .confirm { display: flex; align-items: center; gap: .6rem; min-height: 36px; color: var(--ink); }
  .btn.primary { background: var(--acc); color: var(--acc-ink); }
  .ok { color: var(--ok); }
  .bad { color: var(--crit); }
  .dim { color: var(--ink2); }
  .rollouts { display: grid; gap: .75rem; margin-top: .75rem; }
  .fold { justify-self: start; }
  .rollouts article { display: grid; gap: .75rem; background: var(--s1); border-radius: 4px; padding: 10px 12px; }
  .rollouts article > header { display: flex; flex-wrap: wrap; align-items: start; justify-content: space-between; gap: 8px 16px; }
  .rollouts article > header > div { display: grid; }
  .rollouts ul { display: grid; gap: .5rem; list-style: none; margin: 0; padding: 0; }
  .rollouts li { display: flex; justify-content: space-between; gap: 1rem; border-left: 3px solid var(--ink2); padding: .4rem .6rem; }
  .rollouts li.applied { border-color: var(--ok); }
  .rollouts li.rejected { border-color: var(--crit); }
  .rollouts li.superseded { opacity: .7; }
  .rollouts li div { display: grid; }
  .receipt { text-align: right; max-width: 30rem; }
  @media (max-width: 42rem) { .rollouts li { align-items: stretch; flex-direction: column; } .receipt { text-align: left; } .actions .helper { text-align: left; } }
</style>
