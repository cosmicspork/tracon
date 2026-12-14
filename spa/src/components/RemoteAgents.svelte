<script lang="ts">
  import { onMount } from 'svelte'
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import type { ExternalEvent, RemoteLane, RemoteView } from '../lib/types'
  import { codeSpans } from '../lib/markdown'
  import { ICON } from '../lib/icons'
  import LaneHeader from './LaneHeader.svelte'

  // Agents off this host, through a `[remote]` gateway: apart from the
  // operator's own agents, since they are not the operator. Each is who its
  // gateway's signed token named, grouped by gateway. Read on an interval,
  // as the external lanes are.
  let view = $state<RemoteView | null>(null)
  let open = $state<string | null>(null)
  let log = $state<ExternalEvent[]>([])
  let error = $state<string | null>(null)
  let busy = $state('')

  async function refresh() {
    try {
      view = await api.remote()
      error = null
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    }
  }
  onMount(() => {
    void refresh()
    const timer = setInterval(refresh, 5000)
    return () => clearInterval(timer)
  })

  const lanes = $derived(view?.lanes ?? [])
  const stopped = $derived(view?.stopped ?? [])
  const gateways = $derived([...new Set(lanes.map((l) => l.gateway))])
  // Channels with remote agents that could be stopped: those they called on.
  const running = $derived([...new Set(lanes.map((l) => l.channel))].filter((c) => !stopped.includes(c)))
  const key = (lane: RemoteLane) => `${lane.channel}\u0000${lane.lane}`

  async function toggle(lane: RemoteLane) {
    if (open === key(lane)) {
      open = null
      return
    }
    open = key(lane)
    log = []
    try {
      const { events } = await api.externalEvents(lane.channel)
      log = events.filter((e) => e.lane === lane.lane).slice(-20).reverse()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    }
  }

  async function act(channel: string, stop: boolean) {
    busy = channel
    try {
      await (stop ? api.remoteStop(channel) : api.remoteStart(channel))
      await refresh()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = ''
    }
  }

  const describe = (e: ExternalEvent) => {
    const title = typeof e.payload.title === 'string' ? e.payload.title : ''
    const status = typeof e.payload.status === 'string' ? ` · ${e.payload.status}` : ''
    const state = typeof e.payload.state === 'string' ? ` · ${e.payload.state}` : ''
    if (e.kind === 'tool_call') return title
    if (e.kind === 'tool_result') return `↳ ${title}${status}`
    return `${e.kind.replaceAll('_', ' ')}${title ? ` · ${title}` : ''}${state}`
  }
</script>

{#if view?.enabled && (lanes.length || stopped.length)}
  <section>
    <LaneHeader heading="remote agents" count={lanes.length} hint="agents off this host, through a gateway">
      {#snippet aside()}
        {#each running as channel (channel)}
          <button class="lnk" onclick={() => act(channel, true)} disabled={busy !== ''}>Stop remote agents on {channel}</button>
        {/each}
      {/snippet}
    </LaneHeader>
    {#each stopped as channel (channel)}
      <div class="qrow gutter tone-crit stopped">
        <span class="age"></span>
        <span class="gi" aria-hidden="true">{ICON.failed}</span>
        <span class="body"
          ><span class="ti">remote agents stopped on {channel}</span><span class="qrow-meta"
            ><span>every remote agent's calls on it are refused; your own agents are not</span></span
          ></span
        >
        <span class="side"
          ><button class="lnk" onclick={() => act(channel, false)} disabled={busy !== ''}>Start remote agents</button></span
        >
      </div>
    {/each}
    {#if error}<div class="qrow gutter tone-crit"><span class="age"></span><span class="gi" aria-hidden="true">{ICON.failed}</span><span class="ti">{error}</span></div>{/if}
    {#each gateways as gateway (gateway)}
      <div class="rows">
        <div class="gw">via {gateway}</div>
        {#each lanes.filter((l) => l.gateway === gateway) as lane (key(lane))}
          {@const isOpen = open === key(lane)}
          {@const tone = lane.pending > 0 ? 'wait' : 'none'}
          <div class="lane {tone}" class:open={isOpen}>
            <div class="qrow gutter tone-{tone}">
              <span class="age" title="last call {new Date(lane.last_ms).toLocaleString()}">{formatAge(lane.last_ms, clock.now)}</span>
              <span class="gi" aria-hidden="true">{ICON.subagent}</span>
              <button type="button" class="body" aria-expanded={isOpen} onclick={() => toggle(lane)}>
                <span class="ti"
                  ><span class="fold" aria-hidden="true">{ICON.fold_closed}</span><span class="br">{lane.subject}</span></span
                >
                <span class="qrow-meta">
                  <span><span class="i">{ICON.node_tool}</span>{lane.channel}</span>
                  <span class="chip solid"><span aria-hidden="true">{ICON.mcp_or_plugin_tool}</span> {lane.calls} call{lane.calls === 1 ? '' : 's'}</span>
                  {#if lane.pending}<span class="waiting">{lane.pending} waiting on you</span>{/if}
                </span>
              </button>
              <span class="side"></span>
            </div>
            {#if isOpen}
              <ol class="log">
                {#each log as e (e.seq)}
                  <li>
                    <span class="t">{formatAge(e.at_ms, clock.now)}</span>
                    <span class="gi" aria-hidden="true">{e.kind === 'approval_requested' ? ICON.ask : ICON.mcp_or_plugin_tool}</span>
                    <span class="what">{@html codeSpans(describe(e))}</span>
                  </li>
                {:else}
                  <li class="none"><span></span><span></span><span>nothing logged</span></li>
                {/each}
              </ol>
            {/if}
          </div>
        {/each}
      </div>
    {/each}
  </section>
{/if}

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-width: 0;
  }
  .rows {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .gw {
    font: 12px var(--mono);
    color: var(--dim);
    padding: 0 0 2px 2px;
    overflow-wrap: anywhere;
  }
  .lane {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .qrow.tone-none > .gi {
    color: var(--ink2);
  }
  .qrow.tone-wait > .gi {
    color: var(--acc);
  }
  .body {
    display: block;
    min-width: 0;
    background: none;
    border: 0;
    padding: 0;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .ti {
    display: block;
    overflow-wrap: anywhere;
  }
  .fold {
    display: inline-block;
    font: 12px var(--mono);
    color: var(--dim);
    margin-right: 6px;
    transition: transform 0.12s;
  }
  .open .fold {
    transform: rotate(90deg);
  }
  .waiting {
    color: var(--wait);
  }
  .log {
    list-style: none;
    margin: 0;
    padding: 8px 0 10px;
    background: var(--s1);
    border-radius: 0 0 6px 0;
    box-shadow: inset 3px 0 0 var(--rule);
  }
  .wait .log {
    box-shadow: inset 3px 0 0 var(--wait);
  }
  .log li {
    display: grid;
    grid-template-columns: 52px 22px minmax(0, 1fr);
    column-gap: 10px;
    padding: 3px 14px;
    font: 12px var(--mono);
    color: var(--ink2);
    align-items: baseline;
  }
  .log .t {
    color: var(--dim);
  }
  .log .gi {
    text-align: center;
  }
  .log .what {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--ink);
  }
  .log .none {
    color: var(--dim);
  }
  .stopped .body,
  .stopped .ti {
    display: block;
  }
  @media (max-width: 700px) {
    .log li {
      grid-template-columns: 40px 18px minmax(0, 1fr);
      padding: 3px 10px;
    }
    .log .what {
      white-space: normal;
      overflow-wrap: anywhere;
    }
  }
</style>
