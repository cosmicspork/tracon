<script lang="ts">
  // Every session this node knows about, including the ones put away. The home
  // shows what landed lately; this is where the rest of it lives.
  import { LoadGate } from '@tracon/ui/svelte'
  import SessionRow from '../components/SessionRow.svelte'
  import SignInBanner from '../components/SignInBanner.svelte'
  import TransferInbox from '../components/TransferInbox.svelte'
  import { api } from '../lib/api'
  import { isTerminalState } from '../lib/queue'
  import { store } from '../lib/store.svelte'
  import type { Session } from '../lib/types'

  let showArchived = $state(false)
  let showLegacy = $state(false)
  // `store.sessions` is the whole table, kept current by the stream — the same
  // source the home's short list is derived from.
  const all = $derived([...store.sessions.values()].sort((a, b) => b.created_ms - a.created_ms))
  // A suspended session holds no harness or sandbox: it is not running, and
  // is listed apart, saying what brings it back.
  const running = $derived(
    all.filter((s) => !isTerminalState(s.state) && s.state !== 'suspended' && !s.archived_ms),
  )
  const suspended = $derived(all.filter((s) => s.state === 'suspended' && !s.archived_ms))
  const ended = $derived(all.filter((s) => isTerminalState(s.state) && !s.archived_ms))
  // Legacy sessions are archived too, but they are not the same thing: one is
  // put away and can come back, the other ran a harness this node no longer
  // has and never can. Listing them together would invite the operator to
  // unarchive one and find it will not start.
  const archived = $derived(all.filter((s) => s.archived_ms && !s.legacy_ms))
  const legacy = $derived(all.filter((s) => s.legacy_ms))

  function toggle(s: Session) {
    const call = s.archived_ms ? api.unarchiveSession(s.id) : api.archiveSession(s.id)
    void call.then(() => store.refetch()).catch(() => store.refetch())
  }
</script>

<SignInBanner />

<!-- A session exported from another node arrives here: it becomes a session
     of this node's own, so it is started where sessions are listed. -->
<section class="import" id="import">
  <TransferInbox />
</section>

<LoadGate status={store.loads.sessions} what="sessions" onretry={() => void store.refetch()} retrying={store.refetching}>
  <div class="h4">Running <b>{running.length}</b></div>
  {#if running.length === 0}
    <div class="empty">No sessions running. <a href="/">Start one.</a></div>
  {:else}
    <div class="rows">
      {#each running as s (s.id)}
        <SessionRow session={s} />
      {/each}
    </div>
  {/if}

  {#if suspended.length > 0}
    <div class="h4">Suspended <b>{suspended.length}</b></div>
    <div class="rows">
      {#each suspended as s (s.id)}
        <SessionRow session={s} />
      {/each}
    </div>
  {/if}

  <div class="h4">Ended <b>{ended.length}</b></div>
  {#if ended.length === 0}
    <div class="empty">Nothing has ended yet.</div>
  {:else}
    <div class="rows">
      {#each ended as s (s.id)}
        <SessionRow session={s} onarchive={toggle} />
      {/each}
    </div>
  {/if}

  {#if archived.length}
    <div class="h4">
      Archived <b>{archived.length}</b>
      <button class="lnk r" onclick={() => (showArchived = !showArchived)}
        >{showArchived ? 'hide' : 'show'}</button
      >
    </div>
    {#if showArchived}
      <div class="rows">
        {#each archived as s (s.id)}
          <SessionRow session={s} onarchive={toggle} />
        {/each}
      </div>
    {/if}
  {/if}

  {#if legacy.length}
    <div class="h4">
      Legacy <b>{legacy.length}</b>
      <button class="lnk r" onclick={() => (showLegacy = !showLegacy)}
        >{showLegacy ? 'hide' : 'show'}</button
      >
    </div>
    <div class="empty">
      Their harness is gone; read-only. To carry one forward:
      <code>tracon session reopen &lt;id&gt; --harness claude</code>.
    </div>
    {#if showLegacy}
      <div class="rows">
        {#each legacy as s (s.id)}
          <SessionRow session={s} />
        {/each}
      </div>
    {/if}
  {/if}
</LoadGate>

<style>
  .import {
    background: var(--s1);
    border-radius: 4px;
    padding: 10px 14px;
  }
  .rows {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .h4 .r {
    margin-left: auto;
    font-size: 12.5px;
    letter-spacing: 0;
    text-transform: none;
  }
</style>
