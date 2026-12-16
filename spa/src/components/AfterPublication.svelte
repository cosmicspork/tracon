<script lang="ts">
  // What a published change did after the node published it: its head and
  // each check there, and, on a channel that has the node follow up a failed
  // check, how many follow-ups it made, the session doing it, and a way to
  // stop it on this change.
  import Name from './Name.svelte'
  import { api } from '../lib/api'
  import { shortHash } from '../lib/names'
  import type { FollowUp, ForgeState } from '../lib/types'

  let {
    reviewId,
    forge,
    followUp = $bindable(),
  }: { reviewId: string; forge: ForgeState | null; followUp: FollowUp | null | undefined } = $props()

  let busy = $state(false)
  let error = $state<string | null>(null)

  const checks = $derived(Object.entries(forge?.checks ?? {}))
  const moved = $derived(!!forge?.published_sha && !!forge?.head_sha && forge.head_sha !== forge.published_sha)
  const short = (sha: string | null | undefined) => shortHash(sha ?? '')
  const followNote = $derived.by(() => {
    const f = followUp
    if (!f?.on) return null
    if (f.stopped_ms) return 'stopped following up on this change'
    if (f.capped_ms) return `${f.count} of ${f.max} follow-ups made · waits on you`
    if (f.count > 0) return `follow-up ${f.count} of ${f.max}`
    return `a failed check is handed back, up to ${f.max} times`
  })

  async function stop(on: boolean) {
    busy = true
    error = null
    try {
      followUp = await api.stopFollowUp(reviewId, on)
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

{#if forge && forge.state === 'open' && (checks.length > 0 || followNote)}
  <div class="after m" aria-label="After publication">
    <span class="h">After publication</span>
    {#if forge.published_sha}<span title="the revision the node published">published <code>{short(forge.published_sha)}</code></span>{/if}
    {#if moved}<span class="wait" title="commits the node did not publish">head <code>{short(forge.head_sha)}</code></span>{/if}
    {#each checks as [name, state] (name)}
      <span class="chk {state}"><code>{name}</code> · {state}</span>
    {/each}
    {#if followNote}
      <span>{followNote}</span>
      {#if followUp?.session_id && followUp.count > 0}
        <Name kind="session" id={followUp.session_id} href="/sessions/{followUp.session_id}" />
      {/if}
      {#if followUp?.stopped_ms}
        <button class="lnk" disabled={busy} onclick={() => stop(false)}>Follow up again</button>
      {:else if !followUp?.capped_ms}
        <button class="lnk" disabled={busy} onclick={() => stop(true)}>Stop following up</button>
      {/if}
    {/if}
    {#if error}<span class="crit" role="alert">{error}</span>{/if}
  </div>
{/if}

<style>
  .after {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 14px;
    font: 12.5px var(--sans);
    color: var(--dim);
    margin: 6px 0 0;
  }
  .h {
    color: var(--ink2);
  }
  .passed {
    color: var(--ok);
  }
  .failed,
  .crit {
    color: var(--crit);
  }
  .pending,
  .wait {
    color: var(--wait);
  }
</style>
