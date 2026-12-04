<script lang="ts">
  // At the mesh's home: another node's window asked home to confirm one of
  // its admin actions with a passkey enrolled here (`lib/homeConfirm.ts`).
  // What it is, is that node's account of it; what is confirmed is only
  // that one request on that one node. The proof goes back to the window
  // that opened this one, at the origin of the node that asked (the target,
  // or `via` for an action on a peer), and nowhere else.
  import { api, ApiError } from '../lib/api'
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

<main>
  <section class="sheet" data-testid="home-confirm">
    <h1>Confirm on {name}</h1>
    {#if ask.summary}<p class="what" data-testid="home-confirm-summary">{ask.summary}</p>{/if}
    {#if ask.action}<code class="action">{ask.action}</code>{/if}
    <p class="dim">
      This is what {name} says it is asking. Confirm only if you just asked for it there.
    </p>
    {#if !opener}
      <p class="err">Open this from the node's window: there is nothing here to hand the confirmation to.</p>
    {/if}
    {#if done}
      <p class="done" data-testid="home-confirm-done">Confirmed. {name} carries on; this window closes.</p>
    {:else}
      {#if error}<p class="err" data-testid="home-confirm-problem">{error}</p>{/if}
      <div class="acts">
        <button class="btn p" type="button" onclick={() => void confirm()} disabled={busy || !opener} data-testid="home-confirm-go">
          {busy ? 'Working…' : 'Confirm with passkey'}
        </button>
        <button class="lnk" type="button" onclick={close} disabled={busy}>Cancel</button>
      </div>
    {/if}
  </section>
</main>

<style>
  main {
    min-height: 100dvh;
    display: grid;
    place-items: center;
    padding: 24px 16px;
  }
  .sheet {
    display: grid;
    gap: 12px;
    width: min(440px, 100%);
    background: var(--s1);
    border-radius: 6px;
    padding: 24px 20px;
  }
  h1 {
    margin: 0;
    font: 600 17px var(--sans);
    color: var(--ink);
    overflow-wrap: anywhere;
  }
  p {
    margin: 0;
    color: var(--ink2);
    font-size: 13.5px;
    line-height: 1.5;
  }
  .what {
    color: var(--ink);
    font: 500 14px var(--sans);
    overflow-wrap: anywhere;
  }
  .action {
    font: 12.5px var(--mono);
    color: var(--ink);
    background: var(--s2);
    border-radius: 4px;
    padding: 6px 8px;
    overflow-wrap: anywhere;
  }
  .dim {
    color: var(--dim);
  }
  .done {
    color: var(--ink);
    font-weight: 500;
  }
  .err {
    color: var(--crit);
    font: 12.5px var(--mono);
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 16px;
  }
</style>
