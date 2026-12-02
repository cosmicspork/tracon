<script lang="ts">
  import { onMount } from 'svelte'
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import {
    laneKey,
    liveness,
    loadDismissals,
    prune,
    saveDismissals,
    visibleLanes,
    type Dismissals,
  } from '../lib/externalLanes'
  import { formatAge } from '../lib/format'
  import type { ExternalEvent, ExternalLane, ExternalView } from '../lib/types'
  import { codeSpans } from '../lib/markdown'
  import { ICON } from '../lib/icons'
  import LaneHeader from './LaneHeader.svelte'

  // Harnesses the operator runs themselves have no session: what they did is
  // grouped by the label each gives, for the last day, plus anything still
  // waiting on the operator. Read on an interval; a lane is a summary, and a
  // few seconds behind is fine for one.
  let view = $state<ExternalView | null>(null)
  let dismissed = $state<Dismissals>(loadDismissals())
  let open = $state<string | null>(null)
  let log = $state<ExternalEvent[]>([])
  let error = $state<string | null>(null)
  let starting = $state('')

  async function refresh() {
    try {
      view = await api.external()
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

  const lanes = $derived(view ? visibleLanes(view.lanes, dismissed) : [])
  const hidden = $derived(view ? view.lanes.length - lanes.length : 0)
  const stopped = $derived(view?.stopped ?? [])

  function dismiss(lane: ExternalLane) {
    dismissed = prune({ ...dismissed, [laneKey(lane)]: lane.last_ms }, view?.lanes ?? [])
    saveDismissals(dismissed)
    if (open === laneKey(lane)) open = null
  }
  function showAll() {
    dismissed = {}
    saveDismissals(dismissed)
  }

  async function toggle(lane: ExternalLane) {
    const key = laneKey(lane)
    if (open === key) {
      open = null
      return
    }
    open = key
    log = []
    try {
      const { events } = await api.externalEvents(lane.channel)
      log = events.filter((e) => e.lane === lane.lane).slice(-20).reverse()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    }
  }

  async function start(channel: string) {
    starting = channel
    try {
      await api.externalStart(channel)
      await refresh()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      starting = ''
    }
  }

  // Each logged kind's icon and colour, as the transcript draws them.
  const iconOf = (e: ExternalEvent): { icon: string; tone: string } => {
    const status = typeof e.payload.status === 'string' ? e.payload.status : ''
    switch (e.kind) {
      case 'work_closed':
        return { icon: ICON.closed, tone: 'ink2' }
      case 'approval_requested':
        return { icon: ICON.ask, tone: 'wait' }
      case 'pipeline_follow':
        if (status === 'failed') return { icon: ICON.failed, tone: 'crit' }
        if (status === 'passed' || status === 'success') return { icon: ICON.passed, tone: 'ok' }
        if (status === '') return { icon: ICON.duration, tone: 'ink2' }
        return { icon: ICON.passed, tone: 'ok' }
      case 'tool_call':
      case 'tool_result':
        return typeof e.payload.title === 'string' && e.payload.title.startsWith('submit_review')
          ? { icon: ICON.submitted, tone: 'ink2' }
          : { icon: ICON.mcp_or_plugin_tool, tone: 'ink2' }
      default:
        return { icon: ICON.mcp_or_plugin_tool, tone: 'ink2' }
    }
  }
  // An approval it asked for that is still open is waiting on you.
  const waitingOnYou = (e: ExternalEvent, lane: ExternalLane) =>
    e.kind === 'approval_requested' && lane.pending > 0 && e.payload.state === undefined

  // A call and its result read as the call; anything else (an approval asked
  // or decided, an item closed) says what it was.
  const describe = (e: ExternalEvent) => {
    const title = typeof e.payload.title === 'string' ? e.payload.title : ''
    const status = typeof e.payload.status === 'string' ? ` · ${e.payload.status}` : ''
    const state = typeof e.payload.state === 'string' ? ` · ${e.payload.state}` : ''
    if (e.kind === 'tool_call') return title
    if (e.kind === 'tool_result') return `↳ ${title}${status}`
    if (e.kind === 'pipeline_follow' && Array.isArray(e.payload.changes)) {
      return `pipeline ${e.payload.pipeline_id} · ${(e.payload.changes as string[]).join(' · ')}`
    }
    return `${e.kind.replaceAll('_', ' ')}${title ? ` · ${title}` : ''}${state}`
  }
</script>

{#if view?.enabled && (lanes.length || hidden || stopped.length)}
  <section>
    <LaneHeader heading="your own agents" count={lanes.length} hint="external harnesses on this node's channels">
      {#snippet aside()}
        {#if hidden}<button class="lnk" onclick={showAll}>show {hidden} dismissed</button>{/if}
      {/snippet}
    </LaneHeader>
    {#each stopped as channel (channel)}
      <div class="qrow gutter tone-crit stopped">
        <span class="age"></span>
        <span class="gi" aria-hidden="true">{ICON.failed}</span>
        <span class="body"
          ><span class="ti">broker access stopped on {channel}</span><span class="qrow-meta"
            ><span>every external agent's calls on it are refused</span></span
          ></span
        >
        <span class="side"
          ><button class="lnk" onclick={() => start(channel)} disabled={starting !== ''}>Start broker access</button></span
        >
      </div>
    {/each}
    {#if error}<div class="qrow gutter tone-crit"><span class="age"></span><span class="gi" aria-hidden="true">{ICON.failed}</span><span class="ti">{error}</span></div>{/if}
    <div class="rows">
      {#each lanes as lane (laneKey(lane))}
        {@const state = liveness(lane)}
        {@const isOpen = open === laneKey(lane)}
        {@const tone = lane.pending > 0 ? 'wait' : state === 'running' ? 'run' : 'gone'}
        <div class="lane {tone}" class:open={isOpen}>
          <div class="qrow gutter tone-{tone === 'gone' ? 'none' : tone}">
            <span class="age" title="last call {new Date(lane.last_ms).toLocaleString()}">{formatAge(lane.last_ms, clock.now)}</span>
            <span class="gi" aria-hidden="true">{ICON.subagent}</span>
            <button type="button" class="body" aria-expanded={isOpen} onclick={() => toggle(lane)}>
              <span class="ti"
                ><span class="fold" aria-hidden="true">{ICON.fold_closed}</span><span class="br">{lane.lane ?? 'unlabelled'}</span></span
              >
              <span class="qrow-meta">
                <span><span class="i">{ICON.node_tool}</span>{lane.channel}</span>
                <span class="chip solid"><span aria-hidden="true">{ICON.mcp_or_plugin_tool}</span> {lane.calls} call{lane.calls === 1 ? '' : 's'}</span>
                <span
                  class:acc={state === 'running'}
                  title={state === 'running'
                    ? `${lane.running} process${lane.running === 1 ? '' : 'es'} running`
                    : state === 'gone'
                      ? 'its process has exited'
                      : 'it did not say which process it is'}
                  >{#if state === 'running'}<span class="i">{ICON.ring_or_spinner}</span>running{:else if state === 'gone'}exited{:else}unknown{/if}</span
                >
                {#if lane.pending}<span class="waiting">{lane.pending} waiting on you</span>{/if}
              </span>
            </button>
            <span class="side"
              ><button type="button" class="dis" title="Hide until it calls again" onclick={() => dismiss(lane)}>dismiss</button></span
            >
          </div>
          {#if isOpen}
            <ol class="log">
              {#each log as e (e.seq)}
                {@const look = iconOf(e)}
                <li>
                  <span class="t">{formatAge(e.at_ms, clock.now)}</span>
                  <span class="gi {look.tone}" aria-hidden="true">{look.icon}</span>
                  <span class="what"
                    >{@html codeSpans(describe(e))}{#if waitingOnYou(e, lane)}<span class="sep"> · </span><span class="waiting">waiting on you</span>{/if}</span
                  >
                </li>
              {:else}
                <li class="none"><span></span><span></span><span>nothing logged</span></li>
              {/each}
            </ol>
          {/if}
        </div>
      {/each}
    </div>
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
  }
  .lane {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  /* Exited: grey, and the name in the quieter ink. */
  .qrow.tone-none > .gi {
    color: var(--dim);
  }
  .qrow.tone-none .br {
    color: var(--ink2);
  }
  .qrow.tone-run > .gi,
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
  .acc {
    color: var(--acc);
  }
  .waiting {
    color: var(--wait);
  }
  .dis {
    background: none;
    border: 0;
    color: var(--ink2);
    font: 13px var(--sans);
    cursor: pointer;
    padding: 6px 4px;
  }
  .dis:hover {
    color: var(--ink);
  }
  /* The log in the same gutter as the row, the bar carried on beside it. */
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
  .run .log {
    box-shadow: inset 3px 0 0 var(--acc);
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
  .log .sep {
    color: var(--dim);
  }
  .gi.wait {
    color: var(--wait);
  }
  .gi.crit {
    color: var(--crit);
  }
  .gi.ok {
    color: var(--ok);
  }
  .gi.ink2 {
    color: var(--ink2);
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
