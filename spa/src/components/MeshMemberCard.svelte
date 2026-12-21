<script lang="ts">
  // A hub member the mesh's signed node list leaves out (#1658): one card for
  // the mesh, raised by the node that holds the operator key and answerable
  // from any listed node. Each fact says who vouches for it. Adding it to the
  // list, or declining it, signs with the operator key: on the node that
  // raised it that is its passkey (or Confirm at home), from a peer the
  // operator's word carried there. Neither is ever queued for a node that
  // cannot be reached.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { meshMemberCard } from '../lib/mesh-cards'
  import { cannotReach, nodeLabel } from '../lib/nodes'
  import { shortHash } from '../lib/names'
  import { store } from '../lib/store.svelte'
  import type { Permission } from '../lib/types'

  let { permission, done }: { permission: Permission; done?: () => void } = $props()

  const card = $derived(meshMemberCard(permission))
  const owner = $derived(nodeLabel(store.nodes, permission.node_id))
  const away = $derived(cannotReach(store.nodes, store.mesh, permission.node_id))
  const peer = $derived(store.node?.id !== permission.node_id)
  let compared = $state(false)
  let busy = $state(false)
  let error = $state<string | null>(null)

  function when(ms: number | null | undefined): string {
    return ms ? formatAge(ms, clock.now) : 'unknown'
  }

  async function act(option: 'allow_once' | 'reject_once' | 'decline_remove') {
    busy = true
    error = null
    try {
      await api.answer(permission.id, option, option === 'allow_once' ? { ...card?.raw, compared: true } : undefined)
      await store.refetch()
      done?.()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

{#if card}
  <div class="line qrow gutter tone-wait" data-testid="mesh-member-card">
    <span class="age" title={new Date(permission.created_ms).toLocaleString()}>{formatAge(permission.created_ms, clock.now)}</span>
    <span class="gi" aria-hidden="true">{ICON.warning}</span>
    <span class="body">
      <span class="ti"><em>Not in the node list</em>{card.name || `node ${shortHash(card.node_id)}`}</span>
      <span class="qrow-meta">
        <span>fingerprint <code>{card.fingerprint ?? card.node_id}</code></span>
        <span>id <code>{shortHash(card.node_id)}</code></span>
        {#if peer}<span>raised by {owner}</span>{/if}
      </span>
      <dl class="facts">
        <dt>Its own signature</dt>
        <dd class:bad={card.binding !== 'valid'}>
          {card.binding === 'valid'
            ? 'valid: its sealing key is signed by its node id'
            : card.binding === 'invalid'
              ? 'invalid: its sealing key is not signed by its node id'
              : 'missing: it has not signed a sealing key'}
        </dd>
        <dt>Held here</dt>
        <dd>
          {card.held.count
            ? `${card.held.count} frame${card.held.count === 1 ? '' : 's'} signed by its key, held since ${when(card.held.first_ms)}, last ${when(card.held.last_ms)}`
            : 'no frames from it yet'}
        </dd>
        <dt>The hub says</dt>
        <dd>
          admitted by {card.hub.admitted_by_line}{card.hub.admitted_ms ? ` ${when(card.hub.admitted_ms)}` : ''} ·
          {card.hub.connected ? 'connected now' : `not connected${card.hub.last_seen_ms ? `, last seen ${when(card.hub.last_seen_ms)}` : ''}`}
          {#if card.hub.channels.length}· channels {card.hub.channels.join(', ')}{/if}
          <span class="word">(the hub's word only)</span>
        </dd>
      </dl>
      {#if away}
        <span class="why">{owner} raised this card and can't be reached now ({away}): adding or declining it signs there, so it waits for {owner}.</span>
      {:else}
        <label class="compare">
          <input type="checkbox" bind:checked={compared} disabled={busy || card.binding !== 'valid'} />
          I compared this fingerprint with the one the node itself shows
        </label>
        {#if card.binding !== 'valid'}
          <span class="why">It can't be added while its signature is {card.binding}. Declining it works.</span>
        {/if}
      {/if}
      {#if error}<span class="fail">{error}</span>{/if}
    </span>
    {#if !away}
      <span class="side">
        <button class="lnk" disabled={busy || !compared || card.binding !== 'valid'} onclick={() => act('allow_once')}>Add to the node list</button>
        <button class="lnk d" disabled={busy} onclick={() => act('reject_once')}>Decline</button>
        {#if card.removable}
          <button class="lnk d" disabled={busy} onclick={() => act('decline_remove')}>Decline and remove from the hub</button>
        {/if}
      </span>
    {/if}
  </div>
{/if}

<style>
  .line {
    display: grid;
    grid-template-columns: 52px 22px minmax(0, 1fr) auto;
    column-gap: 10px;
    align-items: start;
    padding: 10px 0 10px 14px;
  }
  .age {
    font: 12px var(--mono);
    color: var(--dim);
    padding-top: 2px;
    white-space: nowrap;
  }
  .gi {
    font: 14px/20px var(--mono);
    text-align: center;
    color: var(--wait);
  }
  .body {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .ti {
    overflow-wrap: anywhere;
  }
  .ti em {
    margin-right: 8px;
    color: var(--wait);
  }
  code {
    overflow-wrap: anywhere;
  }
  .facts {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: 2px 12px;
    margin: 2px 0;
    font-size: 12.5px;
  }
  .facts dt {
    color: var(--dim);
  }
  .facts dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .bad {
    color: var(--crit);
  }
  .word,
  .why {
    color: var(--ink2);
  }
  .compare {
    display: flex;
    gap: 8px;
    align-items: baseline;
    font-size: 12.5px;
  }
  .d {
    color: var(--crit);
  }
  .fail {
    color: var(--crit);
    font: 12px var(--mono);
  }
  .side {
    display: flex;
    gap: 12px;
    align-items: baseline;
    padding: 0 14px 0 10px;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  @media (max-width: 700px) {
    .line {
      grid-template-columns: 40px 18px minmax(0, 1fr);
      padding: 10px 10px;
    }
    .side {
      grid-column: 3;
      justify-content: flex-start;
      padding: 6px 0 0;
    }
  }
</style>
