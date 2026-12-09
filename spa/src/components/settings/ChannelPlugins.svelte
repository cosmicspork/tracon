<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  // Where each plugin's data lives on the shown channel (#1303): the node
  // the channel's record names as its owner, for a plugin whose manifest
  // opts in (`replica = "snapshot"`). A plugin that does not keeps its data
  // on each node. Only a node that holds the operator key names an owner,
  // or moves the data to another node.
  import { api } from '../../lib/api'
  import { nodeDisplayName } from '../../lib/names'
  import { store } from '../../lib/store.svelte'
  import { pluginDataRow } from '../../lib/pluginOwners'
  import type { ChannelPlugins } from '../../lib/types'

  let { channel }: { channel: string } = $props()

  let listing = $state<ChannelPlugins | null>(null)
  let error = $state('')
  let busy = $state('')
  let picked = $state<Record<string, string>>({})

  const nodeName = (id: string) => nodeDisplayName(store.nodes, id)

  async function load(ch: string) {
    try {
      const got = await api.channelPlugins(ch)
      if (ch === channel) {
        listing = got
        error = ''
      }
    } catch (cause) {
      if (ch === channel) error = cause instanceof Error ? cause.message : String(cause)
    }
  }

  $effect(() => {
    listing = null
    void load(channel)
  })

  // While a move this node asked for waits for the owner, look again.
  $effect(() => {
    if (!listing?.plugins.some((p) => p.moving)) return
    const ch = channel
    const timer = setInterval(() => void load(ch), 5000)
    return () => clearInterval(timer)
  })

  const rows = $derived(
    (listing?.plugins ?? []).map((p) => ({
      plugin: p,
      row: pluginDataRow(p, listing?.holders ?? [], listing?.can_set ?? false, nodeName, listing?.self ?? ''),
    })),
  )

  async function setOwner(plugin: string, choices: string[]) {
    const node = picked[plugin] ?? choices[0]
    if (!node || busy) return
    busy = plugin
    error = ''
    try {
      await api.setPluginOwner(channel, plugin, node)
      await load(channel)
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
  }
</script>

{#if error || rows.length}
  <Card
    title="Plugins"
    note="Where each plugin's data lives on this channel. A plugin that opts in has one owner node, named by the operator key, which sends the channel's other nodes a read copy after each change; moving its data to another node waits for the owner to stop taking writes and send a last copy. Any other plugin keeps its own data on every node."
  >
    {#if error}<p class="crit" role="alert">{error}</p>{/if}
    <ul class="plugins">
      {#each rows as { plugin, row } (plugin.name)}
        <li>
          <span class="name">{row.name}</span>
          <span class="owner">
            {#if row.owner}<span class="chip">{row.owner}</span>{/if}<span>{row.ownerText}</span>
          </span>
          <span class="where">{row.elsewhere}</span>
          {#if row.settable && listing}
            <span class="acts">
              <select
                aria-label={row.action === 'Move data' ? `Move ${row.name}'s data to` : `Owner of ${row.name}'s data`}
                value={picked[plugin.name] ?? row.choices[0]}
                onchange={(e) => (picked[plugin.name] = e.currentTarget.value)}
              >
                {#each row.choices as id (id)}<option value={id}>{nodeName(id)}</option>{/each}
              </select>
              <button
                class="btn"
                type="button"
                disabled={busy !== ''}
                onclick={() => void setOwner(plugin.name, row.choices)}
              >
                {busy === plugin.name ? (row.action === 'Move data' ? 'Moving…' : 'Setting…') : row.action}
              </button>
            </span>
          {/if}
        </li>
      {/each}
    </ul>
  </Card>
{/if}

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1.2fr) minmax(0, 1.6fr) auto;
    gap: 10px 12px;
  }
  li {
    display: grid;
    grid-column: 1 / -1;
    grid-template-columns: subgrid;
    align-items: center;
    min-width: 0;
  }
  @media (max-width: 640px) {
    ul {
      grid-template-columns: minmax(0, 1fr);
      gap: 14px;
    }
    li {
      gap: 2px;
    }
  }
  .name {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .owner {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .owner,
  .where {
    color: var(--ink2);
    overflow-wrap: anywhere;
    min-width: 0;
  }
  .acts {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .chip {
    font-size: 0.85em;
    padding: 0 6px;
    border-radius: 4px;
    background: var(--s2);
    color: var(--ink);
  }
  .crit {
    color: var(--crit);
    margin: 0 0 6px;
    overflow-wrap: anywhere;
  }
</style>
