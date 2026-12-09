<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  // A channel binding is shared with its members; it is never a per-device filter.
  import { api } from '../lib/api'
  import { nodeDisplayName } from '../lib/names'
  import { notifyEnabled } from '../lib/peer-admin'
  import { store } from '../lib/store.svelte'

  type Delivery = Awaited<ReturnType<typeof api.putChannelBindings>>['delivery']

  /** Only this channel's, when given (Settings' channel switcher). */
  let { channel: only = '' }: { channel?: string } = $props()
  let pending = $state<{ name: string; enabled: boolean } | null>(null)
  let busy = $state(false)
  let failure = $state('')
  let result = $state<Record<string, Delivery>>({})

  const channels = $derived(store.channels.filter((channel) => !channel.archived && (!only || channel.name === only)))

  const enabled = notifyEnabled

  function nodeNames(ids: string[]): string {
    return ids
      .map((id) => nodeDisplayName(store.nodes, id))
      .join(', ')
  }

  async function save() {
    if (!pending || busy) return
    const change = pending
    busy = true
    failure = ''
    try {
      const response = await api.putChannelBindings(change.name, { 'notify.enabled': change.enabled })
      const delivery = response.delivery
      result = {
        ...result,
        [change.name]: delivery,
      }
      pending = null
      await store.refetch()
    } catch (caught) {
      failure = caught instanceof Error ? caught.message : String(caught)
    } finally {
      busy = false
    }
  }
</script>

<Card title="Shared notifications" note="Whether member nodes push this channel's events to their devices. Shared by every member.">
  {#if failure}<p class="note crit" role="alert">{failure}</p>{/if}
  {#if channels.length === 0}
    <p class="note">No active channels yet.</p>
  {:else}
    <div class="srows">
      {#each channels as channel (channel.name)}
        {@const on = enabled(channel.bindings)}
        {@const members = nodeNames(channel.nodes)}
        {@const delivery = result[channel.name]}
        <div class="srow" class:tone-wait={pending?.name === channel.name}>
          <div class="grow">
            <div class="nm">{channel.name} <span class="chip" class:off={!on}>{on ? 'on' : 'off'}</span></div>
            <div class="qrow-meta">
              <span>affects {channel.nodes.length} node{channel.nodes.length === 1 ? '' : 's'}{members ? `: ${members}` : ''}</span>
              {#if delivery}
                <span class="delivery" class:bad={delivery.state === 'failed'}>
                  {#if delivery.state === 'local'}
                    saved here only
                  {:else if delivery.state === 'queued'}
                    {#if delivery.handed_to !== null}
                      saved · queued for {delivery.handed_to} node{delivery.handed_to === 1 ? '' : 's'}
                    {:else}
                      saved · queued for members
                    {/if}
                  {:else}
                    saved · distribution incomplete{delivery.error ? `: ${delivery.error}` : ''}
                  {/if}
                </span>
              {/if}
            </div>
            {#if pending?.name === channel.name}
              <div class="body" role="status">
                {pending.enabled ? 'Turn on' : 'Turn off'} notifications for every listed node’s registered devices? This changes
                the channel for every member.
              </div>
            {/if}
          </div>
          <div class="ra">
            {#if pending?.name === channel.name}
              <button class="btn p" onclick={save} disabled={busy}>{busy ? 'Saving…' : 'Confirm change'}</button>
              <button class="lnk" onclick={() => (pending = null)} disabled={busy}>Cancel</button>
            {:else}
              <button class="lnk" onclick={() => (pending = { name: channel.name, enabled: !on })} disabled={busy}>
                Turn {on ? 'off' : 'on'}
              </button>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  {/if}
</Card>

<style>
  .delivery.bad {
    color: var(--crit);
  }
</style>
