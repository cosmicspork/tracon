<script lang="ts">
  // The one switcher for Settings' node-scope cards (#1299): which node
  // they read and change, this one or a peer administered from here, and
  // from where. Shown only when there is a peer to pick. A peer runs a
  // change only with the operator's word for it, signed by the operator
  // key, confirmed here or at the mesh's home with a prompt naming it.
  import { nodeChoices } from '../../lib/peer-admin'
  import { nodeDisplayName } from '../../lib/names'
  import { settingsNode } from '../../lib/settingsNode.svelte'
  import { store } from '../../lib/store.svelte'
  import { ICON } from '../../lib/icons'

  const choices = $derived(nodeChoices(store.nodes))
  const self = $derived(store.node?.id ?? '')
  const target = $derived(settingsNode.node ? store.nodes.find((n) => n.id === settingsNode.node) : null)
  // A peer that left the mesh is no longer one to pick.
  $effect(() => {
    // Not before the list has loaded: a link that names a peer is picked
    // before the nodes arrive.
    if (settingsNode.node && store.nodes.length && !store.nodes.some((n) => n.id === settingsNode.node)) settingsNode.pick('')
  })
</script>

{#if choices.length > 1}
  {#if target}
    <span class="held">
      editing {nodeDisplayName(store.nodes, target.id)} from {nodeDisplayName(store.nodes, self)}{#if !target.reachable}{' · '}<span
          title="Nothing here reaches it until it returns.">unreachable</span
        >{/if}
    </span>
  {/if}
  <label class="pick" title="A change on a peer carries the operator's word, signed by the operator key">
    <span aria-hidden="true">{ICON.runner}</span>
    <select
      class="select"
      aria-label="Node to administer"
      value={settingsNode.node}
      onchange={(event) => settingsNode.pick(event.currentTarget.value)}
    >
      {#each choices as choice (choice.id)}<option value={choice.id}>{choice.label}</option>{/each}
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
