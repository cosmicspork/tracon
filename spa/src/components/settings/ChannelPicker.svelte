<script lang="ts">
  // The one switcher for Settings' Channels tab (#1300): which channel its
  // cards read and change. Everything under it is that channel's, on every
  // node that holds it.
  import { pickableChannels, settingsChannel, shownChannel } from '../../lib/settingsChannel.svelte'
  import { nodeDisplayName } from '../../lib/names'
  import { store } from '../../lib/store.svelte'
  import { ICON } from '../../lib/icons'

  const choices = $derived(pickableChannels(store.channels))
  const shown = $derived(shownChannel(store.channels, settingsChannel.channel))
  const holders = $derived(store.channels.find((c) => c.name === shown)?.nodes ?? [])
  const names = $derived(holders.map((id) => nodeDisplayName(store.nodes, id)))
</script>

{#if choices.length}
  {#if names.length}
    <span class="held">held by {names.join(', ')} · changes here reach {names.length === 1 ? 'it' : names.length === 2 ? 'both' : `all ${names.length}`}</span>
  {/if}
  <label class="pick">
    <span aria-hidden="true">{ICON.branch}</span>
    <select class="select" aria-label="Channel to show" value={shown} onchange={(event) => settingsChannel.pick(event.currentTarget.value)}>
      {#each choices as c (c.name)}<option value={c.name}>{c.name}</option>{/each}
    </select>
  </label>
{/if}

<style>
  .held {
    font: 12.5px var(--sans);
    color: var(--ink2);
    min-width: 0;
    overflow-wrap: anywhere;
  }
</style>
