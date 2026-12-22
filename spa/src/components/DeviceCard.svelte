<script lang="ts">
  // A window waiting on a device approval (#1657): a node's one card for
  // every window asking to sign in, or one window's step-up. It is on every
  // node of the mesh, so the operator can answer from whichever they are
  // signed in to. The card never approves by itself: approving asks for the
  // code the asking window shows, then the passkey (or the operator's word
  // for the node that holds the request). On that node it is the approve
  // page's own decision; from another node it is an answer carried there,
  // which is never queued, so Approve is not offered while that node can't
  // be reached. Deny may wait for it.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { codeComplete } from '../lib/device'
  import { formatAge, formatExpiry } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { deviceCard, type DeviceRequest } from '../lib/mesh-cards'
  import { cannotReach, nodeLabel } from '../lib/nodes'
  import { StepUpCancelled } from '../lib/stepup.svelte'
  import { store } from '../lib/store.svelte'
  import type { Permission } from '../lib/types'

  let { permission, done }: { permission: Permission; done?: () => void } = $props()

  const card = $derived(deviceCard(permission))
  const owner = $derived(nodeLabel(store.nodes, permission.node_id))
  const away = $derived(cannotReach(store.nodes, store.mesh, permission.node_id))
  const peer = $derived(store.node?.id !== permission.node_id)
  let opened = $state<string | null>(null)
  let code = $state('')
  let busy = $state(false)
  let error = $state<string | null>(null)

  async function run(step: () => Promise<unknown>) {
    busy = true
    error = null
    try {
      await step()
      opened = null
      code = ''
      await store.refetch()
      done?.()
    } catch (e) {
      if (!(e instanceof StepUpCancelled)) error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }

  // On the node that holds the request, the approve page's own routes; from
  // another node, an answer to the card that the holder decides.
  const approve = (r: DeviceRequest) =>
    run(() =>
      peer
        ? api.answer(permission.id, 'allow_once', { request_id: r.id, user_code: code })
        : api.deviceApprove(r.id, code),
    )
  const deny = (r: DeviceRequest) =>
    run(() => (peer ? api.answer(permission.id, 'reject_once', { request_id: r.id }) : api.deviceDeny(r.id)))
  const denyAll = () => run(() => api.answer(permission.id, 'deny_all'))

  function where(r: DeviceRequest): string {
    return [r.agent, r.addr ? `from ${r.addr}` : null].filter(Boolean).join(' · ') || 'a window'
  }
</script>

{#if card}
  <div class="line qrow gutter tone-wait" data-testid="device-card">
    <span class="age" title={new Date(permission.created_ms).toLocaleString()}>{formatAge(permission.created_ms, clock.now)}</span>
    <span class="gi" aria-hidden="true">{ICON.ask}</span>
    <span class="body">
      {#if card.kind === 'sign-in'}
        <span class="ti"><em>Sign in</em>{permission.title}{peer ? ` on ${owner}` : ''}</span>
      {:else}
        <span class="ti"><em>Confirm</em>{card.summary ?? card.action ?? 'an admin action'}{peer ? ` on ${owner}` : ''}</span>
        <span class="qrow-meta">
          {#if card.action}<span><code>{card.action}</code></span>{/if}
          {#if card.requester_session}
            <span>asked by session <code>{card.requester_session}</code>{card.requester_delegated_from ? `, itself approved by ${card.requester_delegated_from}` : ''}</span>
          {/if}
        </span>
      {/if}
      <ul class="requests">
        {#each card.requests as r (r.id)}
          <li data-testid="device-card-request">
            <span class="who">{where(r)}</span>
            <span class="qrow-meta">
              <span>asked {formatAge(r.created_ms, clock.now)} ago</span>
              <span>{formatExpiry(r.expires_ms, clock.now)}</span>
              {#if r.tries_left < 3}<span>{r.tries_left} {r.tries_left === 1 ? 'try' : 'tries'} left</span>{/if}
            </span>
            {#if opened === r.id}
              <label class="codefield">
                <span>Code that window shows</span>
                <input
                  class="input code"
                  bind:value={code}
                  placeholder="XXXX-XXXX"
                  maxlength="12"
                  autocomplete="off"
                  autocapitalize="characters"
                  autocorrect="off"
                  spellcheck="false"
                  disabled={busy}
                  data-testid="device-card-code"
                />
              </label>
            {/if}
            <span class="acts">
              {#if !away}
                {#if opened === r.id}
                  <button class="lnk" disabled={busy || !codeComplete(code)} onclick={() => approve(r)}>Approve</button>
                  <button class="lnk" disabled={busy} onclick={() => ((opened = null), (code = ''))}>Cancel</button>
                {:else}
                  <button class="lnk" disabled={busy} onclick={() => ((opened = r.id), (code = ''))}>Approve…</button>
                {/if}
              {/if}
              <button class="lnk d" disabled={busy} onclick={() => deny(r)}>Deny</button>
            </span>
          </li>
        {/each}
      </ul>
      {#if away}
        <span class="why">{owner} holds {card.kind === 'sign-in' ? 'these requests' : 'this request'} and can't be reached now ({away}): approving runs there, so it can't be approved from here until {owner} is back. Denying is taken when it returns.</span>
      {:else}
        <span class="why">Approve only a window in front of you: type the code it shows. Didn't just ask? Deny it.</span>
      {/if}
      {#if error}<span class="fail">{error}</span>{/if}
    </span>
    <span class="side">
      {#if card.kind === 'sign-in' && card.requests.length > 1}
        <button class="lnk d" disabled={busy} onclick={denyAll}>Deny all</button>
      {/if}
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
  .requests {
    list-style: none;
    margin: 2px 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .requests li {
    display: flex;
    flex-direction: column;
    gap: 2px;
    border-left: 2px solid var(--line);
    padding-left: 10px;
  }
  .who {
    overflow-wrap: anywhere;
    font-size: 13px;
  }
  .codefield {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 12.5px;
    max-width: 220px;
  }
  .code {
    font-family: var(--mono);
    letter-spacing: 0.08em;
  }
  .acts {
    display: flex;
    gap: 12px;
    align-items: baseline;
  }
  .why {
    color: var(--ink2);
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
