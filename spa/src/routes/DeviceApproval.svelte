<script lang="ts">
  // The browser end of a device approval: another window (the desktop app,
  // or a browser with no passkey) asked to be signed in or to confirm an
  // admin action, and sent its operator here. They compare the code with the
  // one that window shows, and approve with a passkey or deny.
  import { api, ApiError } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { Banner, Placeholder } from '@tracon/ui/svelte'
  import { ICON } from '../lib/icons'
  import {
    approvalHead,
    cannotApprove,
    codeComplete,
    settled,
    type DeviceApprovalView,
  } from '../lib/device'
  import { formatAge, formatExpiry } from '../lib/format'
  import { passkeysSupported } from '../lib/passkey'
  import { StepUpCancelled } from '../lib/stepup.svelte'

  let { id, ondone }: { id: string; ondone: () => void } = $props()

  let view = $state<DeviceApprovalView | null>(null)
  let error = $state<string | null>(null)
  let busy = $state(false)
  let code = $state('')

  async function load() {
    try {
      view = await api.deviceApproval(id)
      error = null
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'the node did not answer'
    }
  }

  $effect(() => {
    void load()
  })

  const blocked = $derived(view ? cannotApprove(view, passkeysSupported()) : null)
  const done = $derived(view ? settled(view.status) : null)
  // Waiting on the operator: amber. Settled: approved reads ok, the rest
  // (denied, expired, revoked) quiet.
  const OUTCOME: Record<string, string> = { approved: 'Approved', consumed: 'Approved', denied: 'Denied', expired: 'Expired', revoked: 'Cancelled' }
  const tone = $derived(!view || !done ? 'wait' : view.status === 'approved' || view.status === 'consumed' ? 'ok' : 'dim')
  const head = $derived.by(() => {
    if (!view) return null
    const h = approvalHead(view)
    if (!done) return h
    return { lead: OUTCOME[view.status] ?? view.status, rest: view.kind === 'sign-in' ? 'Sign in another window' : h.rest }
  })

  async function decide(approve: boolean) {
    if (busy || !view) return
    busy = true
    error = null
    try {
      if (approve) await api.deviceApprove(id, code)
      else await api.deviceDeny(id)
    } catch (err) {
      if (!(err instanceof StepUpCancelled)) error = err instanceof Error ? err.message : String(err)
    } finally {
      busy = false
      await load()
    }
  }
</script>

<main class="gate">
  <div class="col" data-testid="device-approval">
    {#if !view && !error}
      <Placeholder shape="detail" what="the request" />
    {:else if !view}
      <Banner tone="dim" icon={ICON.ask}>
        <strong>Approve a request</strong> {error}
        {#snippet action()}<button class="lnk" type="button" onclick={ondone}>Close</button>{/snippet}
      </Banner>
    {:else if head}
      <div class="qrow gutter tone-{tone}">
        <span class="age">{formatAge(view.created_ms, clock.now)}</span>
        <span class="gi" aria-hidden="true">{done && tone === 'ok' ? ICON.check_mark : ICON.ask}</span>
        <div>
          <div class="ti" data-testid="device-approval-headline"><em>{head.lead}</em>{' '}{head.rest}</div>
          {#if !done}<div class="qrow-meta"><span>waiting, {formatExpiry(view.expires_ms, clock.now)}</span></div>{/if}
        </div>
      </div>
      <section class="card on-s1">
        {#if done}
          <p class="ink" data-testid="device-approval-done">{done}</p>
        {:else}
          <p class="ink">
            Type the code the window you are {view.kind === 'sign-in' ? 'signing in' : 'using'} shows. Didn't just ask? Deny it.
          </p>
          <label class="field">
            <span>Code from that window</span>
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
              data-testid="device-approval-code"
            />
            {#if blocked}<small class="note crit">{blocked}</small>{/if}
            {#if view.code_tries_left < 3}
              <small>{view.code_tries_left} {view.code_tries_left === 1 ? 'try' : 'tries'} left before it is denied.</small>
            {/if}
          </label>
        {/if}
        <dl class="kv">
          {#if view.kind === 'step-up' && view.action}
            <dt>Action</dt>
            <dd><code>{view.action}</code></dd>
          {/if}
          {#if view.requester_session}
            <dt>Session</dt>
            <dd><code>{view.requester_session}</code>{#if view.requester_delegated_from}{' · '}signed in by approval from {view.requester_delegated_from}{/if}</dd>
          {/if}
          {#if view.requester_agent}
            <dt>Claims to be</dt>
            <dd>“{view.requester_agent}”</dd>
          {/if}
          {#if view.requester_addr}
            <dt>From</dt>
            <dd><code>{view.requester_addr}</code> · as reported</dd>
          {/if}
        </dl>
        {#if view.same_session && !done}
          <p class="note">This is the window that asked.</p>
        {/if}
        {#if done}
          <div class="row"><button class="btn p" type="button" onclick={ondone}>Done</button></div>
        {:else}
          {#if error}<p class="note crit" data-testid="device-approval-problem">{error}</p>{/if}
          <div class="row">
            <button
              class="btn p"
              type="button"
              onclick={() => void decide(true)}
              disabled={busy || !!blocked || !codeComplete(code)}
              data-testid="device-approve"
            >
              {busy ? 'Working…' : view.local ? 'Approve' : 'Approve with passkey'}
            </button>
            <button class="btn d" type="button" onclick={() => void decide(false)} disabled={busy} data-testid="device-deny">
              Deny
            </button>
          </div>
        {/if}
      </section>
    {/if}
  </div>
</main>
