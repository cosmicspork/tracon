<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  // Another node's node.toml, read and edited from here over the mesh. Any
  // mesh member reads it; a refusal is shown as it came, with nothing to
  // edit. Otherwise the Configuration form edits it, offering only the keys
  // the peer lets a peer change; each save carries the operator's word,
  // confirmed here (a passkey off this machine) or at the mesh's home, with
  // a prompt naming the peer and what changes. `only` shows one table read-only, as Repositories shows
  // `[[repo]]`.
  import { settingsNode } from '../../lib/settingsNode.svelte'
  import { untrack } from 'svelte'
  import ConfigForm from './ConfigForm.svelte'
  import { api } from '../../lib/api'
  import { store } from '../../lib/store.svelte'
  import type { PeerNodeConfig } from '../../lib/types'

  let { only = '' }: { only?: string } = $props()

  const peers = $derived(store.nodes.filter((node) => !node.is_self))
  // The peer Settings' switcher picks; this card shows only for one.
  const selected = $derived(settingsNode.node)
  let cfg = $state<PeerNodeConfig | null>(null)
  let refusal = $state('')
  let busy = $state('')

  const shown = $derived(
    cfg === null || !only ? '' : JSON.stringify(cfg.document[only] ?? [], null, 2),
  )
  async function load(id: string) {
    cfg = null
    refusal = ''
    if (!id) return
    busy = 'load'
    try {
      cfg = await api.nodeConfig(id)
    } catch (cause) {
      refusal = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
  }

  $effect(() => {
    const id = selected
    untrack(() => void load(id))
  })
</script>

<Card
  id={only ? 'peer-repositories' : 'peer-config'}
  title={only ? 'A peer’s repositories' : 'A peer’s node.toml'}
  note="Edit another node's configuration. Each change carries the operator's word, signed by the operator key here or at the mesh's home."
>
  {#if peers.length === 0}
    <div class="empty">No peers. Pair a hub and enroll another node to administer it from here.</div>
  {:else}
    {#if busy === 'load'}
      <small>Reading…</small>
    {:else if refusal}
      <div class="empty bad">
        <small>{refusal}</small>
      </div>
    {:else if cfg}
      {#if only}
        <pre class="toml">{shown}</pre>
      {:else}
        {#key selected}<ConfigForm nodeId={selected} />{/key}
      {/if}
    {/if}
  {/if}
</Card>

<style>
  .toml {
    max-height: 22rem;
    overflow: auto;
    background: var(--s2);
    border-radius: 4px;
    padding: 10px 12px;
    font-size: 12px;
    white-space: pre-wrap;
    word-break: break-word;
  }
</style>
