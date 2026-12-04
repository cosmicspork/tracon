<script lang="ts">
  import { onMount } from 'svelte'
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

<details class="inbox">
  <summary>Import a session</summary>
  <p class="consequence">
    Stage a signed package. Starting it creates a new workspace and session.
  </p>
  <div class="actions">
    <label class="upload">
      <span>Signed transfer package</span>
      <input type="file" accept="application/json" onchange={upload} disabled={busy !== null} />
    </label>
    <button class="btn ghost" type="button" onclick={refresh} disabled={loading || busy !== null}>Refresh packages</button>
  </div>
  <label class="model">
    <span>Continuation model</span>
    <small>Leave empty to use the channel phase binding.</small>
    <input bind:value={model} placeholder="Channel default" autocomplete="off" />
  </label>
  {#if loading}
    <p>Reading staged packages…</p>
  {:else if !listed}
    <!-- the error below says why there is no list -->
  {:else if transfers.length === 0}
    <div class="empty">No staged packages.</div>
  {:else}
    <ul>
      {#each transfers as transfer (transfer.id)}
        <li>
          <div class="transfer-meta">
            <strong><Name kind="transfer" id={transfer.candidate_id} /></strong>
            <span>
              {#if transfer.held_by}staged on {nodeDisplayName(store.nodes, transfer.held_by)} · {/if}{transfer.channel} · source node <Name id={transfer.origin_node} label={nodeDisplayName(store.nodes, transfer.origin_node)} /> ·
              {new Date(transfer.created_ms).toLocaleString()} · {transfer.files} file{transfer.files === 1 ? '' : 's'} ·
              {transfer.documents} doc{transfer.documents === 1 ? '' : 's'} · {transfer.memories} memor{transfer.memories === 1 ? 'y' : 'ies'}
              {#if transfer.note}{' · '}note: {transfer.note}{/if}
              {#if transfer.import_state === 'imported'}{' · '}continuation {#if transfer.session_id}<Name kind="session" id={transfer.session_id} href="/sessions/{transfer.session_id}" />{' '}{/if}started{/if}
              {#if transfer.import_state === 'preparing'}{' · '}import outcome unknown{/if}
              {#if transfer.import_state === 'failed'}{' · '}previous import failed; retry is explicit{/if}
            </span>
          </div>
          <button
            class="btn"
            type="button"
            onclick={() => importTransfer(transfer)}
            disabled={busy !== null || (transfer.import_state !== null && transfer.import_state !== 'failed')}
          >
            {busy === transfer.id
              ? 'Preparing isolated workspace…'
              : transfer.import_state === 'imported'
                ? 'Session started'
                : transfer.import_state === 'preparing'
                  ? 'Import outcome unknown'
                  : transfer.import_state === 'failed'
                    ? 'Retry isolated session'
                    : 'Start isolated session'}
          </button>
        </li>
      {/each}
    </ul>
  {/if}
  {#if notice}<p class="ok">{notice}</p>{/if}
  {#if error}<p class="bad">{error}</p>{/if}
</details>

<style>
  summary { cursor: pointer; color: var(--acc); font: 500 13px var(--sans); }
  .consequence, .transfer-meta, .model, .upload, .inbox > p {
    font: 12px var(--mono);
    color: var(--ink2);
  }
  .consequence { margin: 4px 0 10px; }
  .actions {
    display: flex;
    align-items: end;
    flex-wrap: wrap;
    gap: 8px;
  }
  .upload, .model {
    display: grid;
    gap: 3px;
  }
  .upload span, .model span {
    font: 11px var(--mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--ink2);
  }
  .model {
    margin-top: 10px;
  }
  small { color: var(--dim); }
  .model input { width: 100%; }
  ul { list-style: none; margin: 10px 0 0; padding: 0; }
  li {
    display: flex;
    justify-content: space-between;
    gap: 10px;
    align-items: center;
    padding: 10px 0;
    border-top: 1px solid var(--rule);
  }
  .transfer-meta { min-width: 0; }
  strong, .transfer-meta span { display: block; }
  strong { color: var(--ink); font: 600 12px var(--mono); }
  .ghost { background: transparent; color: var(--ink2); }
  .ok { color: var(--ok); }
  .inbox > p.bad { color: var(--crit); }
  @media (max-width: 700px) {
    li {
      align-items: stretch;
      flex-direction: column;
    }
    li .btn {
      width: 100%;
    }
  }
</style>
