<script lang="ts">
  // Every session this node knows about, including the ones put away. The home
  // shows what landed lately; this is where the rest of it lives.
  import { Empty, LoadGate, SectionHeader } from '@tracon/ui/svelte'
  import SessionRow from '../components/SessionRow.svelte'
  import SignInBanner from '../components/SignInBanner.svelte'
  import TransferInbox from '../components/TransferInbox.svelte'
  import { api } from '../lib/api'
  import { isTerminalState } from '../lib/queue'
  import { router } from '../lib/router.svelte'
  import { store } from '../lib/store.svelte'
  import type { Session } from '../lib/types'

  let showArchived = $state(false)
  let showLegacy = $state(false)
  // The import card opens under the head; the #import anchor opens it too,
  // and #import=<id> (a home card or push) opens it on that package.
  let importing = $state(typeof location !== 'undefined' && location.hash.startsWith('#import'))
  const picked = $derived(router.hash.startsWith('#import=') ? decodeURIComponent(router.hash.slice('#import='.length)) : null)
  $effect(() => {
    if (router.hash.startsWith('#import')) importing = true
  })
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

  const counts = $derived(
    [
      `${running.length} running`,
      suspended.length ? `${suspended.length} suspended` : '',
      `${ended.length} ended`,
      archived.length ? `${archived.length} archived` : '',
    ]
      .filter(Boolean)
      .join(' · '),
  )

  function toggle(s: Session) {
    const call = s.archived_ms ? api.unarchiveSession(s.id) : api.archiveSession(s.id)
    void call.then(() => store.refetch()).catch(() => store.refetch())
  }
</script>

<div class="page">
  <div class="phead">
    <h1 class="h4">Sessions{#if store.loads.sessions.loaded}{' '}<b>{counts}</b>{/if}</h1>
    <span class="grow"></span>
    <button class="btn" type="button" aria-expanded={importing} onclick={() => (importing = !importing)}>Import a session</button>
  </div>

  <SignInBanner />

  <!-- A session exported from another node arrives here: it becomes a session
       of this node's own, so it is started where sessions are listed. -->
  {#if importing}<TransferInbox {picked} onclose={() => (importing = false)} />{/if}

  <LoadGate status={store.loads.sessions} what="sessions" onretry={() => void store.refetch()} retrying={store.refetching}>
    <div class="lanes">
      <section class="lane">
        <SectionHeader variant="pill" detail={running.length}>running</SectionHeader>
        {#if running.length === 0}
          <Empty>No sessions running. <a href="/">Start one.</a></Empty>
        {:else}
          {#each running as s (s.id)}<SessionRow session={s} />{/each}
        {/if}
      </section>

      {#if suspended.length > 0}
        <section class="lane">
          <SectionHeader variant="pill" detail={suspended.length} hint="holds no harness or sandbox · says what brings it back">suspended</SectionHeader>
          {#each suspended as s (s.id)}<SessionRow session={s} />{/each}
        </section>
      {/if}

      <section class="lane">
        <SectionHeader variant="pill" detail={ended.length}>ended</SectionHeader>
        {#if ended.length === 0}
          <Empty>Nothing has ended yet.</Empty>
        {:else}
          {#each ended as s (s.id)}<SessionRow session={s} onarchive={toggle} />{/each}
        {/if}
      </section>

      {#if archived.length}
        <section class="lane">
          <SectionHeader variant="pill" detail={archived.length}>
            archived
            {#snippet aside()}<button class="lnk" type="button" aria-expanded={showArchived} onclick={() => (showArchived = !showArchived)}>{showArchived ? 'hide' : 'show'}</button>{/snippet}
          </SectionHeader>
          {#if showArchived}
            {#each archived as s (s.id)}<SessionRow session={s} onarchive={toggle} />{/each}
          {/if}
        </section>
      {/if}

      {#if legacy.length}
        <section class="lane">
          <SectionHeader variant="pill" detail={legacy.length} hint="harness gone · read-only">
            legacy
            {#snippet aside()}<button class="lnk" type="button" aria-expanded={showLegacy} onclick={() => (showLegacy = !showLegacy)}>{showLegacy ? 'hide' : 'show'}</button>{/snippet}
          </SectionHeader>
          <p class="legacy-note">Their harness is gone; read-only. To carry one forward: <code>tracon session reopen &lt;id&gt; --harness claude</code>.</p>
          {#if showLegacy}
            {#each legacy as s (s.id)}<SessionRow session={s} />{/each}
          {/if}
        </section>
      {/if}
    </div>
  </LoadGate>
</div>

<style>
  .page {
    display: grid;
    gap: 14px;
    min-width: 0;
  }
  .lanes {
    display: grid;
    gap: 14px;
  }
  .lane {
    display: grid;
    gap: 4px;
  }
  .legacy-note {
    font: 12.5px var(--sans);
    color: var(--dim);
    margin: 0 0 2px;
  }
  .legacy-note code {
    color: var(--ink2);
  }
</style>
