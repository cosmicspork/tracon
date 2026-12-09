<script lang="ts">
  // A coordinator's sessions, above its transcript: each with its state,
  // node, where it executes, repository and usage against its budget, and
  // what the coordinator's sessions have spent and hold of the budget they
  // share. A card one of them waits on can be answered here.
  import Name from './Name.svelte'
  import DecisionCard from './DecisionCard.svelte'
  import { api } from '../lib/api'
  import { spent } from '../lib/budget'
  import { sharedUse } from '../lib/coordinator'
  import { isTerminalState } from '../lib/queue'
  import { formatBudget, formatTokens } from '../lib/format'
  import { chipLabel } from '../lib/nodes'
  import { repoLabel } from '../lib/repo'
  import { sessionRunsOn } from '../lib/runtimes'
  import { store } from '../lib/store.svelte'
  import type { StartedSessions } from '../lib/types'

  let {
    id,
    stamp,
    shared = $bindable(null),
  }: {
    id: string
    stamp: string
    /** What its sessions hold of the budget they share, for the header. */
    shared?: { held: number; budget: number | null } | null
  } = $props()

  let started = $state<StartedSessions | null>(null)
  let error = $state<string | null>(null)

  async function load() {
    try {
      started = await api.startedSessions(id)
      error = null
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    }
  }
  // Read again as the coordinator's own state moves, and every few seconds
  // while it is open, since its sessions move on their own.
  $effect(() => {
    void stamp
    void load()
    const timer = setInterval(load, 5000)
    return () => clearInterval(timer)
  })

  const rows = $derived((started?.sessions ?? []).map((s) => store.sessions.get(s.id) ?? s))
  const use = $derived(sharedUse(rows))
  $effect(() => {
    shared = started ? { held: use.held, budget: started.sessions_budget_tokens } : null
  })
  const live = $derived(rows.filter((s) => !isTerminalState(s.state)).length)
</script>

<section class="lane" aria-label="Sessions it started">
  <div class="hd">
    Its sessions
    <span class="dim"
      >· {rows.length} started{live ? `, ${live} at work` : ''} · {formatTokens(use.spent)} spent{started?.sessions_budget_tokens
        ? ` · ${formatTokens(use.held)} of ${formatTokens(started.sessions_budget_tokens)} held between them`
        : ''}</span
    >
  </div>
  {#if error}
    <p class="dim">could not read its sessions · {error}</p>
  {:else if started && rows.length === 0}
    <p class="dim">None yet. The sessions it starts are listed here.</p>
  {/if}
  <ol>
    {#each rows as s (s.id)}
      {@const runsOn = sessionRunsOn(s, store.nodes)}
      <li>
        <div class="row">
          <span class="name"><Name kind="session" id={s.id} href="/sessions/{s.id}" class="lnk" /> <span class="st">· {s.state.replaceAll('_', ' ')}</span></span>
          <span class="dim">{chipLabel(store.nodes, s.node_id)}{runsOn ? ` · ${runsOn}` : ''}</span>
          <span class="dim">{s.repo_path ? repoLabel(s.repo_path) : ''}</span>
          <span class="use">{formatBudget(spent(s), s.budget_tokens)} tok</span>
        </div>
        {#each store.waitingFor(s.id) as p (p.id)}
          <DecisionCard thread={{ kind: 'permission', permission: p }} inline />
        {/each}
      </li>
    {/each}
  </ol>
</section>

<style>
  .lane {
    margin: 12px 0;
    border: 1px solid var(--rule);
    border-radius: 8px;
    padding: 8px 12px;
  }
  .hd {
    font: 13px var(--sans);
  }
  ol {
    list-style: none;
    margin: 8px 0 0;
    padding: 0;
  }
  .row {
    display: grid;
    grid-template-columns: minmax(0, 2fr) minmax(0, 1.2fr) minmax(0, 1fr) auto;
    gap: 10px;
    padding: 6px 8px;
    font: 13px var(--sans);
    color: var(--ink);
  }
  .row > span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .use {
    font: 12px var(--mono);
    color: var(--ink2);
  }
  .st,
  .dim {
    color: var(--dim);
  }
  p {
    margin: 6px 8px;
    font: 13px var(--sans);
  }
  @media (max-width: 640px) {
    .row {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .row > span:nth-child(2),
    .row > span:nth-child(3) {
      display: none;
    }
  }
</style>
