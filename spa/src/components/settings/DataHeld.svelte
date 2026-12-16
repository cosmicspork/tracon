<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  import { onMount } from 'svelte'
  import { api } from '../../lib/api'
  import { countLabel, formatBytes } from '../../lib/data'
  import { store } from '../../lib/store.svelte'
  import type { DataInventory } from '../../lib/types'

  let data = $state<DataInventory | null>(null)
  let error = $state('')
  let busy = $state(false)

  async function load() {
    busy = true
    try {
      data = await api.data()
      error = ''
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = false
    }
  }

  onMount(() => void load())
</script>

<Card
  id="data"
  title="Data on this node"
  note={`What ${store.node?.name ?? 'the serving node'} holds. Nothing is removed until you delete it.`}
>
  {#snippet actions()}
    <a class="lnk" href="/api/maintenance/export" download>Export everything</a>
    <button class="lnk" onclick={() => void load()} disabled={busy}>{busy ? 'Counting…' : 'Count again'}</button>
  {/snippet}
  <p class="how">
    Export writes every record kind to one signed JSONL file (data contract v1) that
    <code>tracon data show</code> reads with nothing running. Credentials and keys are left
    out; transcripts are not, and can still carry anything that passed through a session.
  </p>
  {#if error}
    <p class="crit">{error}</p>
  {:else if !data}
    <p class="dim">Counting…</p>
  {:else}
    <p class="total">
      <b>{formatBytes(data.total_bytes)}</b> in all · the database is {formatBytes(data.database_bytes)}, free pages included
    </p>
    <div class="tablewrap">
      <table class="dt">
        <thead><tr><th>Kind</th><th class="num">Count</th><th class="num">Size</th><th>Delete</th><th>Across the mesh</th></tr></thead>
        <tbody>
          {#each data.holdings as h (h.kind)}
            <tr>
              <td>{h.label}</td>
              <td class="num">{countLabel(h.count, h.unit)}</td>
              <td class="num">{formatBytes(h.bytes)}</td>
              <td>{#if h.delete}<a class="lnk" href={h.delete.path}>{h.delete.label}</a>{:else}<span class="dim">no delete</span>{/if}</td>
              <td class="wrap">{h.propagation}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</Card>

<style>
  .tablewrap { overflow-x: auto; }
  /* A figure and its unit stay together; the sentences beside them take the wrapping. */
  td.num { white-space: nowrap; }
  /* What a row means is a sentence, not a figure. */
  .wrap { white-space: normal; min-width: 18ch; font-family: var(--sans); }
  .how {
    margin: 2px 0 0;
    color: var(--ink2);
    font-size: 0.9em;
  }
  .total {
    margin: 0;
  }
  .dim {
    color: var(--dim);
    margin: 0;
  }
  .crit {
    color: var(--crit);
    margin: 0;
  }
</style>
