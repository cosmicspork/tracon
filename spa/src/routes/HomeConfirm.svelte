<script lang="ts">
  // At the mesh's home: another node's window asked home to confirm one of
  // its admin actions with a passkey enrolled here (`lib/homeConfirm.ts`).
  // What it is, is that node's account of it; what is confirmed is only
  // that one request on that one node. The proof goes back to the window
  // that opened this one, at the origin of the node that asked (the target,
  // or `via` for an action on a peer), and nowhere else.
  import { Banner } from '@tracon/ui/svelte'
  import { api, ApiError } from '../lib/api'
  import { ICON } from '../lib/icons'
  import { HOME_CONFIRM_KIND, type HomeConfirmAsk } from '../lib/homeConfirm'
  import { StepUpCancelled } from '../lib/stepup.svelte'
  import { store } from '../lib/store.svelte'

  let { ask, ondone }: { ask: HomeConfirmAsk; ondone: () => void } = $props()

  let busy = $state(false)
  let error = $state<string | null>(null)
  let done = $state(false)

  const node = $derived(store.nodes.find((n) => n.id === ask.target))
  const name = $derived(node?.name || 'another node')
  const opener = typeof window !== 'undefined' ? window.opener : null

  async function confirm() {
    if (busy) return
    busy = true
    error = null
    try {
      const res = await api.meshConfirm(ask)
      if (!opener) {
        error = "home confirmed it, but the node's window is gone; start again from that window"
        return
      }
      opener.postMessage({ kind: HOME_CONFIRM_KIND, op_hash: res.op_hash, proof: res.proof }, res.origin)
      done = true
      setTimeout(() => window.close(), 400)
    } catch (err) {
      if (!(err instanceof StepUpCancelled)) {
        error = err instanceof ApiError || err instanceof Error ? err.message : String(err)
      }
    } finally {
      busy = false
    }
  }

  function close() {
    ondone()
    if (opener) window.close()
  }
</script>

<main class="gate">
  <div class="col" data-testid="home-confirm">
    {#if done}
      <Banner tone="ok" icon={ICON.check_mark} data-testid="home-confirm-done"><strong>Confirmed</strong> {name} carries on; this window closes.</Banner>
    {:else}
      <div class="qrow gutter tone-wait">
        <span class="age"></span>
        <span class="gi" aria-hidden="true">{ICON.ask}</span>
        <div><div class="ti"><em>Confirm on</em>{' '}{name}</div></div>
      </div>
      {#if !opener}
        <Banner tone="crit" icon={ICON.failed}>Open this from the node's window: there is nothing here to hand the confirmation to.</Banner>
      {/if}
      <section class="card on-s1">
        {#if ask.summary || ask.action}
          <dl class="kv">
            {#if ask.summary}<dt>Asks</dt><dd data-testid="home-confirm-summary">{ask.summary}</dd>{/if}
            {#if ask.action}<dt>Action</dt><dd><code>{ask.action}</code></dd>{/if}
          </dl>
        {/if}
        <p class="note">This is what {name} says it is asking. Confirm only if you just asked for it there.</p>
        {#if error}<p class="note crit" data-testid="home-confirm-problem">{error}</p>{/if}
        <div class="row">
          <button class="btn p" type="button" onclick={() => void confirm()} disabled={busy || !opener} data-testid="home-confirm-go">
            {busy ? 'Working…' : 'Confirm with passkey'}
          </button>
          <button class="lnk" type="button" onclick={close} disabled={busy}>Cancel</button>
        </div>
      </section>
    {/if}
  </div>
</main>
