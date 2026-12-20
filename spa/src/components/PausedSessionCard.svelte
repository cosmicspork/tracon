<script lang="ts">
  // A session the node paused for you (#1656): a sign-in it waits for, the
  // token budget it reached, or the watchdog's signal. It carries on only
  // once you act, so it sits in the decision lane with the way to act: sign
  // in again, raise the budget on the session, or resume or stop it.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { providerCardHref, providerLabel } from '../lib/providers'
  import type { Session } from '../lib/types'

  let { session }: { session: Session } = $props()

  const waits = $derived(session.paused_for!)
  const heading = $derived(
    waits.source === 'sign_in'
      ? `Waiting for a sign-in to ${providerLabel(waits.provider ?? 'its provider')}`
      : waits.source === 'budget'
        ? 'Held at its token budget'
        : 'Paused by the watchdog',
  )
  let busy = $state(false)
  let error = $state<string | null>(null)

  async function act(what: 'resume' | 'stop') {
    busy = true
    error = null
    try {
      await (what === 'resume' ? api.resume(session.id) : api.stop(session.id))
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

<div class="line qrow gutter tone-wait">
  <span class="age" title={new Date(waits.at_ms).toLocaleString()}>{formatAge(waits.at_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{ICON.warning}</span>
  <span class="body">
    <a class="ti" href="/sessions/{session.id}"><em>Paused</em>{session.branch}</a>
    <span class="qrow-meta">
      <span>{heading}</span>
      <span class="chip">{session.channel}</span>
      {#if waits.source === 'sign_in'}
        {#if waits.deadline_ms}
          <span class="why">ends {new Date(waits.deadline_ms).toLocaleString()} if no new sign-in arrives</span>
        {:else}
          <span class="why">carries on by itself once a new sign-in is here</span>
        {/if}
      {:else}
        <span class="why">{waits.reason}</span>
      {/if}
    </span>
    {#if error}<span class="fail">{error}</span>{/if}
  </span>
  <span class="side">
    {#if waits.source === 'sign_in'}
      <a class="lnk" href={providerCardHref(waits.node_id ?? session.node_id)}>Sign in again</a>
    {:else if waits.source === 'budget'}
      <a class="lnk" href="/sessions/{session.id}">Raise the budget</a>
    {:else}
      <button class="lnk" disabled={busy} onclick={() => act('resume')}>Resume</button>
      <button class="lnk" disabled={busy} onclick={() => act('stop')}>Stop</button>
    {/if}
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
    color: inherit;
    text-decoration: none;
    overflow-wrap: anywhere;
  }
  .ti em {
    margin-right: 8px;
    color: var(--wait);
  }
  .why {
    color: var(--ink2);
  }
  .side {
    display: flex;
    gap: 12px;
    align-items: baseline;
    padding: 0 14px 0 10px;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  .fail {
    color: var(--crit);
    font: 12px var(--mono);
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
