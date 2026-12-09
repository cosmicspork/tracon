<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  // Skills, instructions, agents and grants a channel owns that its nodes
  // held differently before the operator key signed them: each waits here,
  // beside what the channel holds, until the operator picks the one the
  // channel keeps (`crate::channel_settings::waiting`). Kept on the nodes
  // that hold the operator key; shown nowhere else.
  import { onMount } from 'svelte'
  import { nodeDisplayName } from '../../lib/names'
  import { api } from '../../lib/api'
  import { store } from '../../lib/store.svelte'
  import type { WaitingChannelSetting } from '../../lib/types'
  import { settingLine, settingName } from '../../lib/channelSettings'

  /** Only this channel's, when given (Settings' channel switcher). */
  let { channel: only = '' }: { channel?: string } = $props()
  let all = $state<WaitingChannelSetting[]>([])
  const waiting = $derived(only ? all.filter((item) => item.channel === only) : all)
  let busy = $state('')
  let error = $state('')
  let note = $state('')

  const nodeName = (id: string) => nodeDisplayName(store.nodes, id)

  async function load() {
    try {
      all = (await api.channelSettingsWaiting()).waiting
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    }
  }

  onMount(() => void load())

  async function keep(item: WaitingChannelSetting, from: string | null) {
    if (busy) return
    busy = `${item.channel}:${item.key}`
    note = ''
    error = ''
    try {
      await api.resolveChannelSetting({ channel: item.channel, key: item.key, from })
      note = `${settingName(item.key)} on ${item.channel} is settled.`
      await load()
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
  }
</script>

{#if waiting.length}
  <Card
    title="Channel settings waiting for you"
    note="Skills, instructions, agents and grants a channel owns are signed by the operator key and the same on every node that holds the channel. Where nodes held them differently before, pick the one the channel keeps."
  >
    {#each waiting as item (`${item.channel}:${item.key}`)}
      <div class="choice">
        <div><strong>{item.channel}</strong> · <code>{settingName(item.key)}</code> <small class="dim">{item.why}</small></div>
        {#if item.record}
          <div class="option">
            <span>The channel's: {item.record.removed ? 'removed' : settingLine(item.kind, item.record.value)}</span>
            <button class="btn" type="button" disabled={busy !== ''} onclick={() => void keep(item, null)}>Keep</button>
          </div>
        {/if}
        {#each item.proposals as proposal (proposal.node)}
          <div class="option">
            <span>From {nodeName(proposal.node)}: {settingLine(item.kind, proposal.value)}</span>
            <button class="btn" type="button" disabled={busy !== ''} onclick={() => void keep(item, proposal.node)}>Keep</button>
          </div>
        {/each}
      </div>
    {/each}
    {#if note}<p class="note">{note}</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </Card>
{/if}

<style>
  .choice { margin: 6px 0; }
  .option { display: flex; gap: 8px; align-items: center; justify-content: space-between; font-size: 12.5px; margin: 4px 0 0 12px; }
  .dim { opacity: 0.7; }
  .error { color: var(--crit, crimson); }
</style>
