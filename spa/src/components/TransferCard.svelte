<script lang="ts">
  // A session package staged on a node, waiting for you to import it
  // (#1654): a move (its source closes once imported), a handoff, or a fork
  // that could not start by itself. Import runs the Import panel's import
  // with its defaults; where those cannot do (a spent budget to name), the
  // card opens the panel on the package instead. Dismiss takes it off the
  // queue and leaves it staged in the panel.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { nodeDisplayName } from '../lib/names'
  import { store } from '../lib/store.svelte'
  import type { TransferWaiting } from '../lib/types'

  let { transfer, done }: { transfer: TransferWaiting & { held_by?: string }; done?: () => void } = $props()

  const node = $derived(transfer.held_by ?? '')
  const from = $derived(nodeDisplayName(store.nodes, transfer.origin_node))
  const heading = $derived(
    transfer.kind === 'move' ? 'Session moved here' : transfer.kind === 'fork' ? 'Fork not started' : 'Session handed off',
  )
  const panel = $derived(`/sessions#import=${encodeURIComponent(transfer.id)}`)
  const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`
  let busy = $state(false)
  let error = $state<string | null>(null)

  async function act(what: 'import' | 'dismiss') {
    busy = true
    error = null
    try {
      if (what === 'import') await api.importTransfer(transfer.id, { confirm: true }, node)
      else await api.dismissTransfer(transfer.id, node)
      done?.()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

<div class="line qrow gutter tone-{transfer.kind === 'fork' ? 'crit' : 'wait'}">
  <span class="age" title={new Date(transfer.created_ms).toLocaleString()}>{formatAge(transfer.created_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{transfer.kind === 'fork' ? ICON.failed : ICON.cost_or_image}</span>
  <span class="body">
    <span class="ti"><em>{heading}</em>{transfer.branch ?? 'a session'}</span>
    <span class="qrow-meta">
      <span>from {from}</span>
      {#if transfer.held_by}<span>staged on {nodeDisplayName(store.nodes, transfer.held_by)}</span>{/if}
      <span class="chip">{transfer.channel}</span>
      <span>{plural(transfer.files, 'file', 'files')} · {plural(transfer.documents, 'doc', 'docs')} · {plural(transfer.memories, 'memory', 'memories')}</span>
      {#if transfer.closes_source}<span class="why">its source session keeps running until you import it, then closes</span>{/if}
      {#if transfer.start_error}<span class="why">could not start: {transfer.start_error}</span>{/if}
      {#if transfer.import_error && transfer.import_error !== transfer.start_error}<span class="why">last import failed: {transfer.import_error}</span>{/if}
      {#if transfer.needs_panel}<span class="why">{transfer.needs_panel}</span>{/if}
      {#if transfer.note}<span>note: {transfer.note}</span>{/if}
    </span>
    {#if error}<span class="fail">{error} · <a class="lnk" href={panel}>open the Import panel</a></span>{/if}
  </span>
  <span class="side">
    {#if transfer.needs_panel}
      <a class="lnk" href={panel}>Import…</a>
    {:else}
      <button class="lnk" disabled={busy} onclick={() => act('import')}>Import</button>
      <a class="lnk" href={panel}>Options</a>
    {/if}
    <button class="lnk" disabled={busy} onclick={() => act('dismiss')}>Dismiss</button>
  </span>
</div>

<style>
  .line {
    display: grid;
    grid-template-columns: 52px 22px minmax(0, 1fr) auto;
    column-gap: 10px;
    align-items: start;
    padding: 10px 0 10px 14px;
  }
  .age {
    font: 12px var(--mono);
    color: var(--dim);
    padding-top: 2px;
    white-space: nowrap;
  }
  .gi {
    font: 14px/20px var(--mono);
    text-align: center;
  }
  .tone-wait .gi,
  .tone-wait .ti em {
    color: var(--wait);
  }
  .tone-crit .gi,
  .tone-crit .ti em {
    color: var(--crit);
  }
  .body {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .ti {
    overflow-wrap: anywhere;
  }
  .ti em {
    margin-right: 8px;
  }
  .why {
    color: var(--ink2);
  }
  .fail {
    color: var(--crit);
    font: 12px var(--mono);
  }
  .side {
    display: flex;
    gap: 12px;
    align-items: baseline;
    padding: 0 14px 0 10px;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  @media (max-width: 700px) {
    .line {
      grid-template-columns: 40px 18px minmax(0, 1fr);
      padding: 10px 10px;
    }
    .side {
      grid-column: 3;
      justify-content: flex-start;
      padding: 6px 0 0;
    }
  }
</style>
