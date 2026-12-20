<script lang="ts">
  import { ICON } from '../../lib/icons'
  import { Card } from '@tracon/ui/svelte'
  // Every node this one knows, with what decides whether it can take work:
  // readiness, harness versions, what runs there and what waits on an
  // operator. It was a screen of its own; on one node it was a single row.
  import { onMount } from 'svelte'
  import { generatedName } from '../../lib/names'
  import Name from '../Name.svelte'
  import { api } from '../../lib/api'
  import { attention } from '../../lib/attention'
  import { formatBytes } from '../../lib/data'
  import { clock } from '../../lib/clock.svelte'
  import { formatAge } from '../../lib/format'
  import { harnessFact, nodeHarnesses, nodeReadiness, outboxLine } from '../../lib/nodes'
  import { limitKey, limitsLine, offeredRuntimes, runtimeAbout, runtimeName, tierName } from '../../lib/runtimes'
  import { store } from '../../lib/store.svelte'

  const nodes = $derived(store.nodes)
  const reachable = $derived(nodes.filter((node) => node.is_self || node.reachable).length)
  const meshed = $derived(store.mesh !== null && store.mesh.hub.state !== 'disabled')

  function running(id: string): number {
    return store.queue.running.filter((session) => session.node_id === id).length
  }

  // Decisions only, for the same reason the rail counts decisions: a review
  // the agent is revising on that node is not an operator waiting.
  function waiting(id: string): number {
    return attention({
      permissions: store.queue.waiting.filter((permission) => permission.node_id === id),
      reviews: store.queue.reviews.filter((review) => review.node_id === id),
      sessions: store.queue.running.filter((session) => session.node_id === id),
      nodes: store.nodes,
      mesh: store.mesh,
      now: clock.now,
    }).count
  }

  // What the serving node holds; a peer's storage is its own to report.
  let held = $state<number | null>(null)
  onMount(() => {
    api.data().then((data) => (held = data.total_bytes), () => (held = null))
  })

  function settingsLink(id: string): string {
    return `/settings?node=${encodeURIComponent(id)}#connections`
  }
</script>

<Card
  title={meshed ? `Nodes · ${reachable} of ${nodes.length} reachable` : 'Nodes'}
  note={meshed ? 'Readiness and harness versions as each node reports them.' : 'This machine only. Pair a hub to add others.'}
>
  {#snippet actions()}
    {#if meshed}<a class="lnk" href="/nodes/enroll">Enroll a new node</a>{/if}
  {/snippet}
  {#if nodes.length === 0}
    <div class="empty">Waiting for the node…</div>
  {:else}
    <div class="srows nodes">
      {#each nodes as node (node.id)}
        {@const readiness = nodeReadiness(node)}
        {@const off = !node.is_self && !node.reachable}
        {@const mismatch = nodeHarnesses(node).some((h) => h.mismatch)}
        {@const waits = waiting(node.id)}
        <!-- The bar is green only for a node that can take work; amber only
             where something waits on the operator. -->
        {@const tone = off ? 'dim' : node.state === 'refused' || mismatch ? 'crit' : waits ? 'wait' : readiness.canRun ? 'ok' : 'dim'}
        <div class="node">
          <div class="qrow gutter tone-{tone}">
            <span class="age">{node.is_self ? 'here' : 'peer'}</span>
            <span class="gi" aria-hidden="true">{ICON.runner}</span>
            <div class="main">
              <div class="ti"><em>{readiness.label}</em>{node.name || generatedName('node', node.id)}<span class="sid"><Name kind="node" id={node.id} /></span></div>
              <div class="qrow-meta">
                <span>{#if off && node.last_seen_ms}last seen {formatAge(node.last_seen_ms, clock.now)}{:else}{readiness.detail}{/if}</span>
              </div>
              <!-- One fact per item, so a long line wraps between facts. -->
              <div class="qrow-meta">
                {#each nodeHarnesses(node) as h (h.id)}<span class="chip solid" class:crit={h.mismatch}>{harnessFact(h)}</span>{/each}
                <span>{node.models.length} offered model{node.models.length === 1 ? '' : 's'}</span>
                <span>{running(node.id)} running</span>
                {#if waits}<span>{waits} awaiting an operator</span>{/if}
                {#if outboxLine(node)}<span title="Frames this peer has queued for the hub, as its last hello said. Past two minutes behind, what is mirrored from it may be stale.">{outboxLine(node)}</span>{/if}
                {#if node.is_self && held !== null}<span>holds <a href="/settings#nodes">{formatBytes(held)}</a></span>{/if}
              </div>
            </div>
            <span class="side">
              <a class="lnk" href={settingsLink(node.id)}>Manage connections</a>
              <a class="lnk" href="/usage">Usage</a>
            </span>
          </div>
          <!-- What each sandbox gives a session, as the composer reads it;
               each limit names the key that sets it. -->
          {#if offeredRuntimes(node).length}
            <div class="tablewrap">
              <table class="dt runtimes" aria-label="What {node.name} can run">
                <thead><tr><th>Sandbox</th><th>Each session gets</th><th>At once</th><th>State</th></tr></thead>
                <tbody>
                  {#each offeredRuntimes(node) as r (r.runtime)}
                    <tr>
                      <td title={runtimeAbout(r.runtime) ?? undefined}>{runtimeName(r.runtime)} · {tierName(r.tier)}{#if r.default}<small> default</small>{/if}</td>
                      <td
                        >{limitsLine(r)}{#if r.limits}<small>{limitKey(r.runtime, 'memory')} · {limitKey(r.runtime, 'cpu')}{r.disk_bytes ? ` · ${limitKey(r.runtime, 'disk')}` : ''}</small>{/if}</td
                      >
                      <td
                        >{r.limits ? (r.max_sessions ? `${r.max_sessions} at once` : 'no limit') : 'unknown'}{#if r.limits}<small>{limitKey(r.runtime, 'max_sessions')}</small>{/if}</td
                      >
                      <td class="state" class:bad={r.ready === false}>{r.ready === true ? 'ready' : r.ready === false ? (r.not_ready ?? 'not ready') : 'unknown'}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {:else}
            <p class="note unknown">limits unknown: {node.name} runs a build that does not say what its runtimes give a session</p>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</Card>

<style>
  .node {
    display: grid;
    gap: 6px;
    min-width: 0;
  }
  .node .qrow {
    --tone-ground: var(--s2);
    border-radius: 0 4px 4px 0;
  }
  .main {
    min-width: 0;
  }
  .sid {
    margin-left: 8px;
    font: 11.5px var(--mono);
    color: var(--dim);
  }
  .side {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 14px;
    align-items: baseline;
    justify-content: flex-end;
  }
  .tablewrap {
    overflow-x: auto;
    margin-left: 84px;
  }
  .runtimes small {
    display: block;
    font: 11px var(--mono);
    color: var(--dim);
  }
  .runtimes .bad {
    color: var(--crit);
  }
  /* Its state is a word or, when not ready, the node's sentence. */
  .runtimes .state {
    font: 13px var(--sans);
  }
  .unknown {
    margin: 0 0 0 84px;
  }
  @media (max-width: 700px) {
    .tablewrap,
    .unknown {
      margin-left: 0;
    }
    .side {
      grid-column: 3;
      justify-content: flex-start;
    }
  }
</style>
