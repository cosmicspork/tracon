<script lang="ts">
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
  import { limitKey, limitsLine, offeredRuntimes, runtimeName, tierName } from '../../lib/runtimes'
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
    <div class="rows">
      {#each nodes as node (node.id)}
        {@const readiness = nodeReadiness(node)}
        {@const off = !node.is_self && !node.reachable}
        {@const mismatch = nodeHarnesses(node).some((h) => h.mismatch)}
        {@const waits = waiting(node.id)}
        <!-- The bar is green only for a node that can take work. -->
        {@const tone = off ? 'dim' : node.state === 'refused' ? 'crit' : mismatch ? 'wait' : readiness.canRun ? 'ok' : 'dim'}
        <div class="node tone-{tone}" class:quiet={!off && node.state !== 'refused' && !mismatch} class:bad={node.state === 'refused'} class:warn={mismatch} class:off class:idle={!readiness.canRun}>
          <div class="head">
            <span class="nm">
              {node.name || generatedName('node', node.id)}
              <small>{node.is_self ? 'serving node' : 'peer'} · <Name kind="node" id={node.id} /></small>
            </span>
            <span class="st">
              <span class="l" class:off={!readiness.canRun} class:bad={node.state === 'refused'} class:warn={mismatch}>
                <span class="chip" class:off={!readiness.canRun} class:bad={node.state === 'refused'} class:warn={mismatch}>{readiness.label}</span>
                {#if off && node.last_seen_ms}
                  · last seen {formatAge(node.last_seen_ms, clock.now)}
                {:else}
                  · {readiness.detail}
                {/if}
              </span>
              <!-- One fact per item, so a long line wraps between facts and
                   none is cut off by the ones before it. -->
              <span class="detail">
                {#each nodeHarnesses(node) as h (h.id)}<span>{harnessFact(h)}</span>{' '}{/each}
                <span>{node.models.length} offered model{node.models.length === 1 ? '' : 's'}</span>
                <span>{running(node.id)} running</span>
                {#if waits}<span>{waits} awaiting an operator</span>{/if}
                {#if outboxLine(node)}<span title="Frames this peer has queued for the hub, as its last hello said. Past two minutes behind, what is mirrored from it may be stale.">{outboxLine(node)}</span>{/if}
                {#if node.is_self && held !== null}<span>holds <a class="lnk" href="/settings#nodes">{formatBytes(held)}</a></span>{/if}
              </span>
            </span>
            <span class="actions">
              <a class="lnk" href={settingsLink(node.id)}>Manage connections</a>
              <a class="lnk" href="/usage">Usage</a>
            </span>
          </div>
          <!-- What each sandbox gives a session, as the composer reads it;
               each limit names the key that sets it. -->
          {#if offeredRuntimes(node).length}
            <table class="runtimes" aria-label="What {node.name} can run">
              <thead><tr><th>Sandbox</th><th>Each session gets</th><th>At once</th><th>State</th></tr></thead>
              <tbody>
                {#each offeredRuntimes(node) as r (r.runtime)}
                  <tr>
                    <td>{runtimeName(r.runtime)} · {tierName(r.tier)}{#if r.default}<small> default</small>{/if}</td>
                    <td
                      >{limitsLine(r)}{#if r.limits}<small>{limitKey(r.runtime, 'memory')} · {limitKey(r.runtime, 'cpu')}{r.disk_bytes ? ` · ${limitKey(r.runtime, 'disk')}` : ''}</small>{/if}</td
                    >
                    <td
                      >{r.limits ? (r.max_sessions ? `${r.max_sessions} at once` : 'no limit') : 'unknown'}{#if r.limits}<small>{limitKey(r.runtime, 'max_sessions')}</small>{/if}</td
                    >
                    <td class:bad={r.ready === false}>{r.ready === true ? 'ready' : r.ready === false ? (r.not_ready ?? 'not ready') : 'unknown'}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {:else}
            <p class="unknown">limits unknown: {node.name} runs a build that does not say what its runtimes give a session</p>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</Card>

<style>
  .rows {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .node {
    --tone-ground: var(--s2);
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    padding-left: 17px;
    border-radius: 4px;
    overflow: hidden;
  }
  /* A node with nothing wrong, or that only cannot take work yet: the bar
     alone. */
  .node.quiet {
    --tone-wash: transparent;
  }
  /* Unreachable: dims, keeps its place, says when it was last seen. */
  .node.off .nm,
  .node.off .st {
    color: var(--dim);
  }
  .head {
    display: grid;
    grid-template-columns: 150px minmax(0, 1fr) auto;
    gap: 0 14px;
    align-items: center;
    padding: 11px 14px 11px 0;
    color: var(--ink);
    min-width: 0;
  }
  .nm {
    font-weight: 600;
    min-width: 0;
  }
  .nm small {
    display: block;
    font: 11.5px var(--mono);
    color: var(--dim);
    font-weight: 400;
  }
  .st {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font: 12.5px var(--mono);
    color: var(--ink2);
    min-width: 0;
  }
  .st span {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .st .l.bad {
    color: var(--crit);
  }
  .st .l.warn {
    color: var(--wait);
  }
  .st .l.off {
    color: var(--dim);
  }
  /* Facts break between one another, never inside one, and the separator
     stays at the end of the line it closes. */
  .st .detail {
    font: 12.5px var(--mono);
    color: var(--ink2);
    white-space: normal;
    overflow: visible;
  }
  .detail > span:not(:last-child)::after {
    content: '·';
    margin-left: 0.7ch;
  }
  /* A figure in a line of text, not a phone-sized button. */
  .detail .lnk {
    display: inline;
    min-height: 0;
    font: inherit;
  }
  .runtimes {
    margin: 0 14px 12px 0;
    border-collapse: collapse;
    font: 12px var(--mono);
    color: var(--ink2);
    width: calc(100% - 14px);
  }
  .runtimes th {
    text-align: left;
    font: 11px var(--mono);
    color: var(--dim);
    font-weight: 400;
    padding: 4px 10px 4px 0;
  }
  .runtimes td {
    padding: 4px 10px 4px 0;
    vertical-align: top;
    border-top: 1px solid var(--rule);
    overflow-wrap: anywhere;
  }
  .runtimes small {
    display: block;
    color: var(--dim);
    font-size: 11px;
  }
  .runtimes td.bad {
    color: var(--crit);
  }
  .unknown {
    margin: 0 14px 12px 0;
    font: 12px var(--mono);
    color: var(--dim);
  }
  .actions {
    display: flex;
    gap: 12px;
    align-items: center;
    white-space: nowrap;
  }
  .node.bad .detail {
    color: var(--crit);
  }
  .node.warn .detail {
    color: var(--wait);
  }
  @media (max-width: 700px) {
    /* One runtime per block on a phone: four columns do not fit. */
    .runtimes thead {
      display: none;
    }
    .runtimes,
    .runtimes tbody,
    .runtimes tr,
    .runtimes td {
      display: block;
    }
    .runtimes tr {
      border-top: 1px solid var(--rule);
      padding: 6px 0;
    }
    .runtimes td {
      border-top: 0;
      padding: 1px 0;
    }
    .head {
      grid-template-columns: minmax(0, 1fr) auto;
      gap: 4px 12px;
    }
    .st {
      grid-column: 1;
    }
    .actions {
      grid-column: 1;
      flex-wrap: wrap;
    }
  }
</style>
