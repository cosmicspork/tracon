<script lang="ts">
  // An operator key a member offered a node that pins none yet (#1659).
  // Nothing anchors it cryptographically: the node trusts no key yet, so its
  // operator compares the fingerprint with the operator key's on a node that
  // holds it, says so, and accepts with that node's own passkey. On a peer
  // the card can only reject it, and links to the member's own interface.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { nodeDisplayName, shortHash } from '../lib/names'
  import Name from './Name.svelte'
  import { store } from '../lib/store.svelte'
  import type { PinCard } from '../lib/types'

  let { pin, done }: { pin: PinCard & { held_by?: string }; done?: () => void } = $props()

  const peer = $derived(pin.held_by ?? '')
  const by = $derived(pin.name || nodeDisplayName(store.nodes, pin.from))
  const member = $derived(nodeDisplayName(store.nodes, pin.member))
  let compared = $state(false)
  let busy = $state(false)
  let error = $state<string | null>(null)

  async function act(what: 'accept' | 'reject') {
    busy = true
    error = null
    try {
      if (what === 'accept') await api.acceptPin({ from: pin.from, identity: pin.identity, compared: true })
      else await api.rejectPin(pin.from, peer)
      done?.()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

<div class="line qrow gutter tone-wait">
  <span class="age" title={new Date(pin.offered_ms).toLocaleString()}>{formatAge(pin.offered_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{ICON.warning}</span>
  <span class="body">
    <span class="ti"><em>Operator key offered</em>{peer ? `to ${member} ` : ''}by {by}</span>
    <span class="qrow-meta">
      <span>fingerprint <code>{pin.fingerprint ?? pin.identity}</code></span>
      {#if pin.policy_version !== null}<span>policy v{pin.policy_version}</span>{/if}
      <span>from <Name id={pin.from} label={shortHash(pin.from)} /></span>
    </span>
    <span class="qrow-meta evidence">
      <span
        >not proof: {pin.peers_same} listed node{pin.peers_same === 1 ? '' : 's'} announce{pin.peers_same === 1 ? 's' : ''} this key{#if pin.peers_other}, {pin.peers_other} announce{pin.peers_other === 1 ? 's' : ''} another{/if}</span
      >
    </span>
    {#if peer}
      <span class="why"
        >Accepted only on {member} itself, with its own passkey{#if pin.public_origin}: <a class="lnk" href="{pin.public_origin}/" target="_blank" rel="noopener">open {member}</a>{/if}.</span
      >
    {:else}
      <label class="compare">
        <input type="checkbox" bind:checked={compared} disabled={busy} />
        I compared this fingerprint with the operator key's fingerprint on a node that holds it
      </label>
    {/if}
    {#if error}<span class="fail">{error}</span>{/if}
  </span>
  <span class="side">
    {#if !peer}
      <button class="lnk" disabled={busy || !compared} onclick={() => act('accept')}>Accept</button>
    {/if}
    <button class="lnk d" disabled={busy} onclick={() => act('reject')}>Reject</button>
  </span>
</div>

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
  .evidence,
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
