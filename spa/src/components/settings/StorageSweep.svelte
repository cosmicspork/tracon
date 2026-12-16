<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  import { api } from '../../lib/api'
  import { store } from '../../lib/store.svelte'
  import type { StorageItem, StorageScheduled } from '../../lib/types'

  let items = $state<StorageItem[] | null>(null)
  let caches = $state(false)
  let builder = $state(false)
  let confirming = $state(false)
  let busy = $state('')
  let error = $state('')
  let note = $state('')
  let scheduled = $state<StorageScheduled | null>(null)

  $effect(() => {
    api.storageSchedule().then(
      (result) => (scheduled = result),
      () => (scheduled = null),
    )
  })

  const local = $derived(store.node?.loopback ?? false)
  const removable = $derived(items?.filter((item) => item.remove) ?? [])
  const kept = $derived(items?.filter((item) => !item.remove && item.kind !== 'builder') ?? [])
  /** The builder's cache, listed for its size whether or not it is reclaimed. */
  const builders = $derived(items?.filter((item) => item.kind === 'builder' && !item.remove) ?? [])

  function bytes(n: number): string {
    const units = ['B', 'kB', 'MB', 'GB', 'TB']
    let value = n
    let unit = 0
    while (value >= 1000 && unit < units.length - 1) {
      value /= 1000
      unit += 1
    }
    return unit === 0 ? `${n} B` : `${value.toFixed(1)} ${units[unit]}`
  }

  function detail(item: StorageItem): string {
    if (item.error) return `could not remove: ${item.error}`
    const size = item.kind === 'builder' && item.size != null ? `${bytes(item.size)} · ` : ''
    return `${item.kind} · ${size}${item.reason}`
  }

  async function sweep(apply: boolean) {
    if (busy) return
    busy = apply ? 'apply' : 'preview'
    error = ''
    note = ''
    try {
      const result = await api.storageSweep(apply, caches, builder)
      scheduled = result
      if (apply) {
        const failed = result.items.filter((item) => item.remove && item.error)
        const removed = result.items.filter((item) => item.removed).length
        const freed = result.items.reduce((sum, item) => sum + (item.freed ?? 0), 0)
        note = `Removed ${removed}.${freed ? ` The builder returned ${bytes(freed)}.` : ''}${failed.length ? ` ${failed.length} could not be removed; see below.` : ''}`
        items = failed.length ? result.items : (await api.storageSweep(false, caches, builder)).items
      } else {
        items = result.items
      }
      confirming = false
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
  }
</script>

<Card
  id="storage"
  title="Runtime storage"
  note="Volumes and directories of finished sessions, workspaces and checks. Removing one ends resuming, exporting and restoring it."
>
  {#if scheduled}
    <p class="dim schedule">{scheduled.scheduled_line}</p>
    {#if scheduled.scheduled.last?.failures.length}
      <details>
        <summary>Not removed by the last automatic sweep · {scheduled.scheduled.last.failures.length}</summary>
        <ul>
          {#each scheduled.scheduled.last.failures as failure (failure.kind + failure.name)}
            <li class="failed"><code>{failure.name}</code> <small>{failure.kind} · {failure.error}</small></li>
          {/each}
        </ul>
      </details>
    {/if}
  {/if}
  {#if !local}
    <p class="blocked">Storage is reclaimed on the node itself.</p>
  {/if}
  <div class="controls">
    <button class="btn" onclick={() => void sweep(false)} disabled={busy !== '' || !local}>
      {busy === 'preview' ? 'Looking…' : items ? 'Look again' : 'Find reclaimable storage'}
    </button>
    <label><input type="checkbox" bind:checked={caches} disabled={busy !== ''} /> Include dependency caches (rebuilt when next needed)</label>
    <label><input type="checkbox" bind:checked={builder} disabled={busy !== ''} /> Include the image builder's cache (shared with your own builds)</label>
  </div>

  {#if items}
    {#if removable.length}
      <ul>
        {#each removable as item (item.kind + item.name)}
          <li class:failed={item.error}>
            <code>{item.name}</code>
            <small>{detail(item)}</small>
          </li>
        {/each}
      </ul>
      {#if confirming}
        <div class="confirm">
          <p>Remove {removable.length} item{removable.length === 1 ? '' : 's'}? This cannot be undone.</p>
          <button class="btn d" onclick={() => void sweep(true)} disabled={busy !== '' || !local}>{busy === 'apply' ? 'Removing…' : `Remove ${removable.length}`}</button>
          <button class="lnk" onclick={() => (confirming = false)} disabled={busy !== ''}>Cancel</button>
        </div>
      {:else}
        <button class="btn" onclick={() => (confirming = true)} disabled={busy !== '' || !local}>Remove {removable.length}…</button>
      {/if}
    {:else}
      <p class="dim">Nothing to reclaim.</p>
    {/if}
    {#if builders.length}
      <ul>
        {#each builders as item (item.kind + item.name)}
          <li><code>{item.name}</code> <small>{detail(item)}</small></li>
        {/each}
      </ul>
    {/if}
    {#if kept.length}
      <details>
        <summary>Kept · {kept.length}</summary>
        <ul>
          {#each kept as item (item.kind + item.name)}
            <li><code>{item.name}</code> <small>{item.reason}</small></li>
          {/each}
        </ul>
      </details>
    {/if}
  {/if}

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if note}<p class="note" role="status">{note}</p>{/if}
</Card>

<style>
  .controls { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 16px; }
  .controls label { display: flex; align-items: center; gap: 6px; color: var(--dim); }
  ul { margin: 0; padding: 0; list-style: none; display: grid; gap: 4px; }
  li { display: grid; gap: 1px; background: var(--s2); border-radius: 4px; padding: 6px 10px; }
  li code { font: 12px var(--mono); overflow-wrap: anywhere; }
  li small { color: var(--dim); }
  li.failed small { color: var(--crit); }
  details summary { cursor: pointer; color: var(--ink2); }
  details ul { margin-top: 6px; }
  .confirm { display: flex; flex-wrap: wrap; align-items: center; gap: 9px; background: var(--wash-crit); border-radius: 4px; padding: 10px 11px; }
  .confirm p { flex-basis: 100%; color: var(--ink2); margin: 0; }
  .dim, .note, .error { margin: 0; font: 12.5px var(--sans); }
  .dim { color: var(--dim); }
  .note { color: var(--ok); }
  .error, .blocked { color: var(--crit); }
  .blocked { margin: 0; background: var(--wash-crit); box-shadow: inset 3px 0 0 var(--crit); padding: 8px 10px; }
</style>
