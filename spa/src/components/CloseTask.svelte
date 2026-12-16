<script lang="ts">
  // Closing the task a review's change belongs to. No session closes the item
  // it holds, so the task stays open through CI and review, and its change's
  // merge closes it. The operator may close it sooner, whatever its state.
  import { api } from '../lib/api'

  let {
    itemId,
    merging = true,
  }: {
    itemId: string
    /** False when this review's change will not merge (rejected, gone): then nothing will close the task for the operator. */
    merging?: boolean
  } = $props()

  let open = $state(false)
  let busy = $state(false)
  let error = $state<string | null>(null)

  async function load() {
    try {
      open = (await api.workItem(itemId)).item?.state === 'open'
    } catch {
      open = false
    }
  }
  $effect(() => {
    void itemId
    void load()
  })

  async function close() {
    if (busy) return
    busy = true
    error = null
    try {
      await api.closeTask(itemId)
      await load()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

{#if open}
  <div class="close">
    <span class="t">{merging ? 'The task closes when its change merges' : 'The task is still open'}</span><span class="sep">·</span>
    <button class="lnk" disabled={busy} onclick={close}>Close task</button>
    {#if error}<span class="err">refused · {error}</span>{/if}
  </div>
{/if}

<style>
  .close {
    display: flex;
    gap: 8px;
    align-items: baseline;
    flex-wrap: wrap;
    margin: 8px 0;
    min-width: 0;
  }
  .t {
    color: var(--ink);
  }
  .sep {
    color: var(--dim);
  }
  .err {
    color: var(--crit);
    font-size: 13px;
    overflow-wrap: anywhere;
  }
</style>
