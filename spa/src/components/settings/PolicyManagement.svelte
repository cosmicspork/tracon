<script lang="ts">
  import { Card, Segmented } from '@tracon/ui/svelte'
  import { clock } from '../../lib/clock.svelte'
  import { formatAge } from '../../lib/format'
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
    return ms ? `${formatAge(ms, clock.now)} ago` : '—'
  }

  function message(error: unknown) {
    return error instanceof Error ? error.message : String(error)
  }

  function pill(node: PolicyNode): { text: string; tone: 'ok' | 'wait' | 'run' | 'dim' } {
    const v = versionOf(node)
    switch (node.standing) {
      case 'installed': return { text: `v${v ?? '?'} · installed`, tone: 'ok' }
      case 'applied': return { text: `v${v ?? '?'} · applied`, tone: 'ok' }
      case 'sending': return { text: 'sending…', tone: 'run' }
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
    {#if status && installed && !status.installed_error && !panel}
      <button class="lnk edit" onclick={() => openPanel('installed')}>Edit policy</button>
    {/if}
    {#if status}<button class="lnk" aria-expanded={showDetails} onclick={() => (showDetails = !showDetails)}>Details</button>{/if}
    <button class="lnk" onclick={() => refresh()} disabled={loading || busy}>Refresh</button>
  {/snippet}

  {#if loading}
    <p class="dim">Reading installed files and the running policy…</p>
  {:else if status}
    <dl class="kv two" aria-label="Running policy">
      <dt>Running</dt>
      <dd
        ><span class="v">v{status.running.version} · {status.running.rule_count} rules</span>
        {#if status.running.trusted}<span class="chip">trusted · running</span>{:else}<span class="chip warn">untrusted · unmatched actions ask</span>{/if}</dd
      >
      <dt>Installed</dt>
      <dd>
        {#if status.installation}
          from {#if status.installation.source_node}{nodeDisplayName(store.nodes, status.installation.source_node)}{:else}unknown{/if} · {when(status.installation.applied_ms)}
        {:else if installed}
          no install record
        {:else}
          nothing installed
        {/if}
      </dd>
      {#if status.key_holders}<dt>Key</dt><dd>{holderNames || 'no node known'}</dd>{/if}
    </dl>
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
          <button class="btn p" onclick={initialize} disabled={busy || !setupConfirmed || !local}>{busy ? 'Initializing…' : 'Create initial signed policy'}</button>
          {#if !local}<p class="helper">Needs the node itself.</p>{/if}
        </div>
      </details>
    {:else}
      {#if newer !== null && !panel}
        <div class="srow tone-run shipped" role="status">
          <p class="grow"><b>v{newer} ships with this build.</b> <span class="dim">{shippedSummary}</span></p>
          <button class="lnk" onclick={() => openPanel('shipped')}>Preview</button>
        </div>
      {/if}

      {#if panel}
        <section class="panel" aria-label="Policy preview">
          <div class="panel-head">
            <span class="title">v{installed.policy.version} → v{draftVersion ?? '?'}{edited ? ' (edited)' : ''}</span>
            <Segmented
              compact
              label="Show the policy as"
              options={[{ value: 'diff', label: 'Diff' }, { value: 'file', label: 'Edit' }]}
              value={view}
              onchange={(v) => (view = v)}
            />
            <span class="spacer"></span>
            {#if edited}
              <button class="lnk" onclick={() => panel && (draft = panel.start)}>{panel.from === 'shipped' ? 'Reset to shipped' : 'Reset to installed'}</button>
            {/if}
            <button class="lnk" onclick={closePanel} disabled={busy}>Cancel</button>
          </div>
          {#if changes}
            <div class="changes" aria-label="Rule changes">
              {#each changes.added as id (id)}<span class="chip solid ok">+ {id}</span>{/each}
              {#each changes.changed as id (id)}<span class="chip solid">~ {id}</span>{/each}
              {#each changes.removed as id (id)}<span class="chip solid crit">− {id}</span>{/each}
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
              <button class="btn p" onclick={sign} disabled={busy || unchanged || !draft.trim()}>
                {busy ? 'Signing…' : `Sign & install v${draftVersion ?? '?'}`}{#if !local && !busy}<span class="key"> · passkey</span>{/if}
              </button>
            {:else}
              <p class="helper">This node does not hold the operator key. {signOn}</p>
            {/if}
          </div>
        </section>
      {/if}

      {#if peers.length && (meshShown || offMesh)}
        <section class="mesh-state" aria-label="Policy on each node">
          <div class="srow standing" class:tone-wait={behind.length > 0} class:tone-ok={!behind.length && !peers.some((n) => n.standing === 'sending')}>
            {#if behind.length}
              <p><b>{behind.length} node{behind.length === 1 ? '' : 's'} run{behind.length === 1 ? 's' : ''} {behindRun}.</b> <span class="dim">This node runs v{installed.policy.version}.</span></p>
              <button class="btn" onclick={push} disabled={pushing}>{pushing ? 'Pushing…' : `Push v${installed.policy.version} to ${behind.length} node${behind.length === 1 ? '' : 's'}`}</button>
            {:else if peers.some((n) => n.standing === 'sending')}
              <p><b>Sending v{installed.policy.version}.</b> <span class="dim">Applied shows once each node confirms.</span></p>
            {:else if peers.some((n) => n.standing === 'unknown')}
              <p><b>Some nodes have not said which policy they run.</b> <span class="dim">This node runs v{installed.policy.version}.</span></p>
            {:else}
              <p><b>Every node runs v{installed.policy.version}.</b></p>
            {/if}
          </div>
          <div class="srows nodes">
            {#each nodes as node (node.node_id)}
              {@const p = pill(node)}
              {@const read = peerBundles[node.node_id]}
              <div class="srow tone-{p.tone === 'wait' ? 'wait' : p.tone === 'run' ? 'run' : 'none'}">
                <div class="grow">
                  <div class="nm">{node.is_self ? nodeDisplayName(store.nodes, node.node_id) : node.name || generatedName('node', node.node_id)} <span class="kind">{node.is_self ? 'this node' : node.app_version ?? (node.reachable ? '' : 'offline')}</span></div>
                </div>
                <div class="ra">
                  <span class="chip" class:warn={p.tone === 'wait'} class:off={p.tone === 'dim'}>{p.text}</span>
                  {#if node.standing === 'behind'}
                    <button class="lnk" aria-expanded={!!peerOpen[node.node_id]} onclick={() => togglePeer(node)}>{peerOpen[node.node_id] ? 'Hide diff' : 'Diff'}</button>
                  {/if}
                </div>
                {#if peerOpen[node.node_id]}
                  <div class="subpart">
                    {#if read === 'loading' || !read}
                      <p class="dim">Reading its policy…</p>
                    {:else if 'error' in read}
                      <p class="bad">{read.error}</p>
                    {:else if PolicyEditor}
                      <small class="note">v{read.version} on {node.name || 'that node'} against v{installed.policy.version} here</small>
                      <PolicyEditor original={read.toml} text={installedText} readonly label="Policy on {node.name} against this node's" />
                    {/if}
                  </div>
                {/if}
              </div>
            {/each}
          </div>
        </section>
      {/if}
    {/if}

    {#if status.rollouts.length}
      <details class="hist">
        <summary>Rollout history</summary>
        <div class="srows rollouts">
          {#each showOlder ? status.rollouts : folded.shown as rollout (rollout.id)}
            <div class="srow rollout">
              <div class="grow">
                <div class="nm">Policy <Name id={rollout.bundle_sha256} label="v{rollout.policy_version}" /></div>
                <div class="qrow-meta"><span>from {nodeDisplayName(store.nodes, rollout.source_node)}</span><span>{when(rollout.created_ms)}</span></div>
                {#each rollout.targets as target (target.node_id)}
                  {@const node = store.nodes.find((candidate) => candidate.id === target.node_id)}
                  <div class="qrow-meta target">
                    <span class="chip" class:bad={target.confirmation === 'rejected'} class:warn={target.confirmation === 'unconfirmed'} class:off={target.confirmation === 'superseded'}>{targetLabel(target)}</span>
                    <span>{node?.name || generatedName('node', target.node_id)}</span>
                    <span>attempts {target.attempts}</span>
                    <span>last sent {when(target.last_sent_ms)}</span>
                    {#if target.detail}<span>{target.detail}</span>{/if}
                    <span>{target.compatibility === 'receipt_capable' ? 'sends receipts' : 'no receipt yet'}</span>
                  </div>
                {/each}
              </div>
              {#if retryable(rollout)}
                <div class="ra">
                  <button class="lnk" onclick={() => retry(rollout)} disabled={retrying === rollout.id}>
                    {retrying === rollout.id ? 'Retrying…' : 'Retry unconfirmed'}
                  </button>
                </div>
              {/if}
            </div>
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
  .v { color: var(--ink); margin-right: 8px; }
  .details code { overflow-wrap: anywhere; font-size: .8rem; }
  .standing > p, .shipped > p { flex: 1 1 20rem; }
  .panel { display: grid; gap: 10px; border-top: 1px solid var(--rule); padding-top: 12px; }
  .panel-head { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 12px; }
  .panel-head .title { font: 600 14px var(--sans); }
  .spacer { flex: 1 1 auto; }
  .changes { display: flex; flex-wrap: wrap; gap: 6px; }
  .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; }
  .actions .helper { flex: 1 1 18rem; text-align: right; }
  .key { opacity: .75; font-weight: 400; }
  .mesh-state { display: grid; gap: 8px; }
  .kind { font: 400 11.5px var(--mono); color: var(--dim); margin-left: 6px; }
  .subpart { flex-basis: 100%; display: grid; gap: 6px; min-width: 0; }
  .target { margin-top: 4px; }
  .details-body { display: grid; gap: 12px; margin-top: 12px; }
  .details-body > .btn { justify-self: start; }
  details { border-top: 1px solid var(--rule); padding-top: 10px; }
  summary { color: var(--acc); cursor: pointer; font-weight: 500; }
  .confirm { display: flex; align-items: center; gap: .6rem; min-height: 36px; color: var(--ink); }
  .ok { color: var(--ok); }
  .bad { color: var(--crit); overflow-wrap: anywhere; }
  .dim { color: var(--ink2); }
</style>
