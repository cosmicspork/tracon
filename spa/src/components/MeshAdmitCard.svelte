<script lang="ts">
  // A joining node answered one of a node's invitations (#1653): a card on
  // every node of the mesh, so the operator can admit from any of them before
  // the joining node stops waiting. Admitting needs the fingerprints compared
  // and the operator's confirmation; it runs on the inviting node, so it is
  // never offered (or queued) while that node can't be reached. Rejecting
  // cancels the invitation and may wait for that node.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge, formatDuration } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { meshAdmitCard } from '../lib/mesh-cards'
  import { cannotReach, nodeLabel } from '../lib/nodes'
  import { store } from '../lib/store.svelte'
  import type { Permission } from '../lib/types'

  let { permission, done }: { permission: Permission; done?: () => void } = $props()

  const card = $derived(meshAdmitCard(permission))
  const inviter = $derived(nodeLabel(store.nodes, permission.node_id))
  const away = $derived(cannotReach(store.nodes, store.mesh, permission.node_id))
  const peer = $derived(store.node?.id !== permission.node_id)
  const left = $derived(card ? card.deadline_ms - clock.now : 0)
  let compared = $state(false)
  let busy = $state(false)
  let error = $state<string | null>(null)

  async function act(option: 'allow_once' | 'reject_once') {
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
  <div class="line qrow gutter tone-wait" data-testid="mesh-admit-card">
    <span class="age" title={new Date(permission.created_ms).toLocaleString()}>{formatAge(permission.created_ms, clock.now)}</span>
    <span class="gi" aria-hidden="true">{ICON.warning}</span>
    <span class="body">
      <span class="ti"><em>Wants to join</em>{card.name || 'A node'}{card.facts ? ` · ${card.facts}` : ''}</span>
      <span class="qrow-meta">
        <span>invitation <code>{card.display_code}</code>{peer ? ` from ${inviter}` : ''}</span>
        <span>shares {card.channels.length ? card.channels.join(', ') : 'no ordinary channel'}</span>
        <span>{left > 0 ? `it stops waiting in ${formatDuration(left)}` : 'it has stopped waiting'}</span>
      </span>
      <dl class="facts">
        <dt>Joining node</dt>
        <dd><code>{card.fingerprint ?? 'fingerprint unavailable'}</code></dd>
        <dt>{peer ? inviter : 'This node'}</dt>
        <dd><code>{card.own_fingerprint ?? 'fingerprint unavailable'}</code></dd>
      </dl>
      {#if away}
        <span class="why">{inviter} opened this invitation and can't be reached now ({away}): admitting runs there, so it waits for {inviter}. Rejecting is taken when it returns.</span>
      {:else}
        <span class="why">Compare both fingerprints with what the joining node printed.</span>
        <label class="compare">
          <input type="checkbox" bind:checked={compared} disabled={busy} />
          I compared these fingerprints and they match
        </label>
      {/if}
      {#if error}<span class="fail">{error}</span>{/if}
    </span>
    <span class="side">
      {#if !away}
        <button class="lnk" disabled={busy || !compared || left <= 0} onclick={() => act('allow_once')}>Admit</button>
      {/if}
      <button class="lnk d" disabled={busy} onclick={() => act('reject_once')}>Reject</button>
    </span>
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
  }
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
