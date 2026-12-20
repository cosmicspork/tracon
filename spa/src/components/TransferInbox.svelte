<script lang="ts">
  import { onMount } from 'svelte'
  import { ICON } from '../lib/icons'
  import { store } from '../lib/store.svelte'
  import { nameOf, nodeDisplayName } from '../lib/names'
  import Name from './Name.svelte'
  import { api } from '../lib/api'
  import { withPeers } from '../lib/interventions'
  import type { CandidateTransfer, TransferInboxItem } from '../lib/types'

  // This node's staged packages, then each reachable peer's, started where
  // each is staged (with the operator's word on a peer, #1299).
  let transfers = $state<(TransferInboxItem & { held_by?: string })[]>([])
  let loading = $state(true)
  // Whether the list was ever read: an unreadable inbox is not an empty one.
  let listed = $state(false)
  let busy = $state<string | null>(null)
  let model = $state('')
  let notice = $state<string | null>(null)
  let error = $state<string | null>(null)
  let fileInput = $state<HTMLInputElement>()

  let { onclose, picked = null }: { onclose?: () => void; picked?: string | null } = $props()

  /** A staged package's look by its import state: fresh, started, outcome
   *  unknown, or failed. */
  function look(state: TransferInboxItem['import_state']): { tone: string; icon: string; done: string | null } {
    if (state === 'imported') return { tone: 'ok', icon: ICON.check_mark, done: 'Session started' }
    if (state === 'preparing') return { tone: 'dim', icon: ICON.warning, done: 'Import outcome unknown' }
    if (state === 'failed') return { tone: 'crit', icon: ICON.failed, done: null }
    return { tone: 'none', icon: ICON.cost_or_image, done: null }
  }

  async function refresh() {
    loading = true
    try {
      const own = (await api.transfers()).transfers
      const peers = store.nodes.filter((node) => !node.is_self && node.reachable)
      const theirs = await Promise.allSettled(peers.map((peer) => api.transfers(peer.id)))
      const held = new Map<string, TransferInboxItem[]>()
      theirs.forEach((r, i) => {
        if (r.status === 'fulfilled') held.set(peers[i].id, r.value.transfers)
      })
      transfers = withPeers(own, held)
      listed = true
      // Opened on one package (a home card or push): bring it into view.
      if (picked) setTimeout(() => document.getElementById('picked-transfer')?.scrollIntoView({ block: 'center' }), 0)
      error = null
    } catch (caught) {
      error = caught instanceof Error ? caught.message : String(caught)
    } finally {
      loading = false
    }
  }

  onMount(refresh)

  async function upload(event: Event) {
    const input = event.currentTarget as HTMLInputElement
    const file = input.files?.[0]
    input.value = ''
    if (!file || busy) return
    busy = 'upload'
    notice = null
    error = null
    try {
      const transfer = JSON.parse(await file.text()) as CandidateTransfer
      const staged = await api.stageTransfer(transfer)
      notice = `Staged ${nameOf('transfer', staged.candidate_id)}. Review it below, then explicitly start an isolated continuation session.`
      await refresh()
    } catch (caught) {
      error = caught instanceof Error ? caught.message : String(caught)
    } finally {
      busy = null
    }
  }

  async function importTransfer(transfer: TransferInboxItem & { held_by?: string }) {
    if (busy) return
    busy = transfer.id
    notice = null
    error = null
    try {
      const body = model ? { confirm: true as const, model } : { confirm: true as const }
      const imported = await api.importTransfer(transfer.id, body, transfer.held_by ?? '')
      notice = `Started isolated continuation ${nameOf('session', imported.session.id)} from immutable candidate ${nameOf('transfer', transfer.candidate_id)}.`
      await refresh()
    } catch (caught) {
      error = caught instanceof Error ? caught.message : String(caught)
    } finally {
      busy = null
    }
  }
</script>

<section class="card on-s1 inbox" id="import" aria-label="Import a session">
  <div class="chead">
    <b>Import a session</b><span class="scope">a signed package becomes a session of this node</span>
    <span class="acts">
      <button class="lnk" type="button" onclick={refresh} disabled={loading || busy !== null}>Refresh packages</button>
      {#if onclose}<button class="lnk" type="button" onclick={onclose}>Close</button>{/if}
    </span>
  </div>
  <p class="note">Stage a signed package. Starting it creates a new workspace and session.</p>
  <div class="grid">
    <div class="field">
      <span>Signed transfer package</span>
      <div class="file">
        <button class="btn" type="button" onclick={() => fileInput?.click()} disabled={busy !== null}>Choose a package…</button>
        <small class="note">.json</small>
        <input class="pkgfile" type="file" accept="application/json" aria-label="Signed transfer package" bind:this={fileInput} onchange={upload} disabled={busy !== null} />
      </div>
    </div>
    <label class="field">
      <span>Continuation model</span>
      <input class="input mono" bind:value={model} placeholder="Channel default" autocomplete="off" />
      <small>Leave empty to use the channel phase binding.</small>
    </label>
  </div>
  {#if loading}
    <p class="note">Reading staged packages…</p>
  {:else if !listed}
    <!-- the error below says why there is no list -->
  {:else if transfers.length === 0}
    <div class="empty">No staged packages.</div>
  {:else}
    <div class="pkgs">
      {#each transfers as transfer (transfer.id)}
        {@const l = look(transfer.import_state)}
        <div class="qrow gutter tone-{l.tone}" class:picked={transfer.id === picked} id={transfer.id === picked ? 'picked-transfer' : undefined}>
          <span class="gi" aria-hidden="true">{l.icon}</span>
          <div>
            <div class="ti"><Name kind="transfer" id={transfer.candidate_id} /></div>
            <div class="qrow-meta">
              {#if transfer.held_by}<span>staged on {nodeDisplayName(store.nodes, transfer.held_by)}</span>{/if}
              <span>{transfer.channel}</span>
              <span>source node <Name id={transfer.origin_node} label={nodeDisplayName(store.nodes, transfer.origin_node)} /></span>
              <span>{new Date(transfer.created_ms).toLocaleString()}</span>
              <span>{transfer.files} file{transfer.files === 1 ? '' : 's'}</span>
              <span>{transfer.documents} doc{transfer.documents === 1 ? '' : 's'}</span>
              <span>{transfer.memories} memor{transfer.memories === 1 ? 'y' : 'ies'}</span>
              {#if transfer.note}<span>note: {transfer.note}</span>{/if}
              {#if transfer.import_state === 'imported'}<span>continuation {#if transfer.session_id}<Name kind="session" id={transfer.session_id} href="/sessions/{transfer.session_id}" />{' '}{/if}started</span>{/if}
              {#if transfer.import_state === 'preparing'}<span>import outcome unknown</span>{/if}
              {#if transfer.import_state === 'failed'}<span>previous import failed; retry is explicit</span>{/if}
            </div>
          </div>
          <span class="side">
            {#if l.done}
              <span class="note">{l.done}</span>
            {:else}
              <button class="btn" type="button" onclick={() => importTransfer(transfer)} disabled={busy !== null}>
                {busy === transfer.id ? 'Preparing isolated workspace…' : transfer.import_state === 'failed' ? 'Retry isolated session' : 'Start isolated session'}
              </button>
            {/if}
          </span>
        </div>
      {/each}
    </div>
  {/if}
  {#if notice}<p class="note ok">{notice}</p>{/if}
  {#if error}<p class="note crit">{error}</p>{/if}
</section>

<style>
  .picked {
    outline: 1px solid var(--acc);
    outline-offset: -1px;
  }
  .grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: 12px 16px;
    align-items: start;
  }
  .file {
    display: flex;
    gap: 10px;
    align-items: center;
    flex-wrap: wrap;
  }
  .pkgfile {
    position: absolute;
    inline-size: 1px;
    block-size: 1px;
    opacity: 0;
    pointer-events: none;
  }
  .pkgs {
    display: grid;
    gap: 4px;
  }
  .pkgs > div {
    --gutter-lead: 0px;
    --gutter-icon: 22px;
    grid-template-columns: var(--gutter-icon) minmax(0, 1fr) auto;
  }
  .pkgs .ti {
    font: 600 13px var(--mono);
  }
  .pkgs .qrow-meta {
    white-space: normal;
  }
  p.note {
    font: 12.5px var(--sans);
    margin: 0;
  }
  @media (max-width: 700px) {
    .grid {
      grid-template-columns: minmax(0, 1fr);
    }
    .pkgs > div {
      grid-template-columns: 18px minmax(0, 1fr);
    }
    .pkgs .side {
      grid-column: 2;
    }
  }
</style>
