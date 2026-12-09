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
    <div class="srows">
      {#each waiting as item (`${item.channel}:${item.key}`)}
        <div class="srow tone-wait">
          <div class="grow">
            <div class="nm">{item.channel} · <code>{settingName(item.key)}</code></div>
            <div class="qrow-meta"><span>{item.why}</span></div>
            <div class="srows options">
              {#if item.record}
                <div class="srow">
                  <div class="grow body">The channel's: {item.record.removed ? 'removed' : settingLine(item.kind, item.record.value)}</div>
                  <div class="ra"><button class="lnk" type="button" disabled={busy !== ''} onclick={() => void keep(item, null)}>Keep</button></div>
                </div>
              {/if}
              {#each item.proposals as proposal (proposal.node)}
                <div class="srow">
                  <div class="grow body">From {nodeName(proposal.node)}: {settingLine(item.kind, proposal.value)}</div>
                  <div class="ra"><button class="lnk" type="button" disabled={busy !== ''} onclick={() => void keep(item, proposal.node)}>Keep</button></div>
                </div>
              {/each}
            </div>
          </div>
        </div>
      {/each}
    </div>
    {#if note}<p class="note">{note}</p>{/if}
    {#if error}<p class="note crit" role="alert">{error}</p>{/if}
  </Card>
{/if}

<style>
  .options {
    margin-top: 8px;
  }
  .options .srow {
    background: var(--s3);
    padding: 6px 10px;
  }
  .options .body {
    margin-top: 0;
  }
</style>
