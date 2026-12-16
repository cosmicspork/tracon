<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  import { onMount } from 'svelte'
  import { admin, type AdminAccess as Access } from '../../lib/admin'

  let { onunlock }: { onunlock?: () => void } = $props()

  let access = $state<Access | null>(null)
  let token = $state('')
  let busy = $state(false)
  let error = $state('')

  async function refresh() {
    try {
      access = await admin.access()
      error = ''
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    }
  }

  async function unlock() {
    const supplied = token.trim()
    if (!supplied || busy) return
    busy = true
    error = ''
    try {
      await admin.login(supplied)
      token = ''
      await refresh()
      if (access?.authenticated) onunlock?.()
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = false
    }
  }

  onMount(() => {
    void refresh()
  })
</script>

<Card id="admin-access" title="Administrator access">
  {#snippet actions()}
    {#if access?.authenticated}
      <small class="dim">Unlocked for this browser</small>
    {:else}
      <span class="chip off">locked</span>
    {/if}
  {/snippet}

  {#if !access?.authenticated && access?.token_configured}
    <form class="unlock" onsubmit={(event) => { event.preventDefault(); void unlock() }}>
      <div class="fgrid">
        <label class="field">
          <span>Operator token</span>
          <input class="input" type="password" autocomplete="current-password" bind:value={token} disabled={busy} />
          <small>Unlock with this node's operator token.</small>
        </label>
      </div>
      <div class="form-acts">
        <button class="btn p" type="submit" disabled={busy || !token.trim()}>{busy ? 'Unlocking…' : 'Unlock'}</button>
      </div>
    </form>
  {:else if !access?.authenticated}
    <p class="note">No operator token yet. Create the first one on the node itself.</p>
    {#if access?.local}<a class="lnk" href="/settings#nodes">Create operator access in Nodes</a>{/if}
  {/if}

  {#if access && !access.local}
    <p class="note">Remote: mesh and rollouts only. Recovery and signing need the node itself.</p>
  {/if}
  {#if error}<p class="note crit" role="alert">{error}</p>{/if}
</Card>

<style>
  .unlock {
    display: grid;
    gap: 10px;
  }
</style>
