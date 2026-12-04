<script lang="ts">
  // The one switcher for Settings' Channels tab (#1300): which channel its
  // cards read and change. Everything under it is that channel's, on every
  // node that holds it.
  import { pickableChannels, settingsChannel, shownChannel } from '../../lib/settingsChannel.svelte'
  import { nodeDisplayName } from '../../lib/names'
  import { store } from '../../lib/store.svelte'

  const choices = $derived(pickableChannels(store.channels))
  const shown = $derived(shownChannel(store.channels, settingsChannel.channel))
  const holders = $derived(store.channels.find((c) => c.name === shown)?.nodes ?? [])
  const names = $derived(holders.map((id) => nodeDisplayName(store.nodes, id)))
</script>

{#if choices.length}
  <div class="switcher">
    <label class="channel">
      Channel
      <select aria-label="Channel to show" value={shown} onchange={(event) => settingsChannel.pick(event.currentTarget.value)}>
        {#each choices as c (c.name)}<option value={c.name}>{c.name}</option>{/each}
      </select>
    </label>
    {#if names.length}
      <span class="held">held by {names.join(', ')} · changes here reach {names.length === 1 ? 'it' : names.length === 2 ? 'both' : `all ${names.length}`}</span>
    {/if}
  </div>
{/if}

<style>
  .switcher {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 12px;
    margin: 0 0 12px;
  }
  .channel {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
    color: var(--dim);
  }
  .held {
    font: 12px var(--mono);
    color: var(--ink2);
  }
</style>
