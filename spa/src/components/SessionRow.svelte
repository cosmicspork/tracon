<script lang="ts">
  import { spent } from '../lib/budget'
  import { clock } from '../lib/clock.svelte'
  import { humanizeError } from '../lib/errors'
  import { externalAgent, formatAge, formatBudget, formatDuration } from '../lib/format'
  import { nameOf } from '../lib/names'
  import { nodeById, nodeLabel } from '../lib/nodes'
  import { sessionRunsOn } from '../lib/runtimes'
  import { repoLabel } from '../lib/repo'
  import { store } from '../lib/store.svelte'
  import { meterShare, sessionIcon, sessionTone } from '../lib/tone'
  import { ICON } from '../lib/icons'
  import type { Session } from '../lib/types'

  let {
    session,
    onarchive = null,
  }: { session: Session; onarchive?: ((s: Session) => void) | null } = $props()

  const failure = $derived(humanizeError(session.last_error))

  const tone = $derived(sessionTone(session))
  // A harness the operator runs themselves has no turn, no budget, and no
  // repository; saying "Running · main" of it would be three lies.
  const external = $derived(session.harness_id === 'external')
  // A session whose harness the node no longer has. Readable, never
  // launchable: saying "Closed" of it would leave the operator to work out
  // why it cannot be resumed.
  const legacy = $derived(session.legacy_ms != null)
  const kind = $derived(
    legacy
      ? `Archived · ${session.harness_id} ${session.harness_version}`
      : {
      starting: 'Starting',
      running: external ? 'Attached' : session.turn_active ? 'Working' : 'Running',
      paused: external ? 'Broker access paused' : 'Paused',
      waiting_on_you: 'Waiting on you',
      waiting_on_check: 'Waiting on a check',
      queued_for_check: 'Queued for room to check',
      suspended: session.held_on?.length ? 'Suspended · waiting on you' : 'Suspended · published',
      closed:
        session.end_reason === 'detached'
          ? 'Detached'
          : session.end_reason === 'killed_user'
            ? external
              ? 'Broker access stopped'
              : 'Killed'
            : session.end_reason === 'node_restart'
              ? 'Ended · node restarted'
            : session.end_reason === 'provider_exhausted'
              ? 'Ended · provider exhausted'
            : session.end_reason === 'harness_died'
              ? 'Ended · harness died'
              : session.end_reason === 'continued'
                ? 'Continued'
            : session.end_reason === 'item_close'
              ? 'Ended · task closed'
              : session.end_reason === 'phase_done'
                ? session.phase === 'plan'
                  ? 'Planned'
                  : 'Reviewed'
                : 'Closed',
      killed_budget: 'Killed · budget',
      failed: 'Failed',
    }[session.state],
  )
  // A managed clone's last segment is `repo`; the one above it is its name.
  const repo = $derived(repoLabel(session.repo_path))
  const owner = $derived(nodeById(store.nodes, session.node_id))
  const stale = $derived(owner !== undefined && !owner.is_self && !owner.reachable)
  // An ended session's last update is when it ended, and showing that as a
  // bare number reads as how long it ran. Say which: how long it took, with
  // the moment it happened on hover.
  const ended = $derived(
    session.state === 'closed' || session.state === 'failed' || session.state === 'killed_budget',
  )
  const when = $derived(new Date(session.updated_ms).toLocaleString())
  const used = $derived(spent(session))
  const share = $derived(external ? null : meterShare(used, session.budget_tokens))
  const icon = $derived(sessionIcon(session))
  const runner = $derived(nodeLabel(store.nodes, session.node_id))
  // Where it executes, beside the node that supervises it; absent until placed.
  const runsOn = $derived(sessionRunsOn(session, store.nodes))
</script>

<!-- The row is the transcript's gutter: age | icon | what it is | spend.
     The archive control sits on the same surface, after the link. -->
<div class="line qrow gutter tone-{tone}" class:stale>
  <a class="row" href="/sessions/{session.id}">
    {#if ended}
      <span class="age" title="ended {when}">ran {formatDuration(session.updated_ms - session.created_ms)}</span>
    {:else}
      <!-- Time since it started: the last update moves with every refetch and
           every event, which reads as a timer restarting. -->
      <span class="age" title="started {new Date(session.created_ms).toLocaleString()} · last update {when}"
        >{formatAge(session.created_ms, clock.now)}</span
      >
    {/if}
    <span class="gi" aria-hidden="true">{icon}</span>
    <span class="body">
      <span class="ti"><em>{kind}</em><span class="br">{session.branch}</span><span class="sid" title={session.id}>{nameOf('session', session.id)}</span></span>
      <span class="qrow-meta">
        {#if stale && owner?.last_seen_ms}<span>last seen {formatAge(owner.last_seen_ms, clock.now)}</span>{/if}
        {#if external}
          <span>your own harness</span>
          {#if externalAgent(session.harness_session_id, session.harness_agent)}<span><span class="i">{ICON.subagent}</span>{externalAgent(session.harness_session_id, session.harness_agent)}</span>{/if}
          <span><span class="i">{ICON.node_tool}</span>{session.channel}</span>
        {:else}
          {#if session.repo_path}<span><span class="i">{ICON.repo}</span>{repo}</span>{/if}
          <span><span class="i">{ICON.thought_or_model}</span>{session.model.split('/').at(-1)}</span>
          <span><span class="i">{session.phase === 'plan' ? ICON.plan_update : ICON.execute}</span>{session.phase}</span>
          <span><span class="i">{ICON.node_tool}</span>{session.channel}</span>
        {/if}
        <span title="supervised by {runner}"><span class="i">{ICON.harness}</span>{runner}</span>
        {#if runsOn}<span title="where it executes"><span class="i">{ICON.runner}</span>{runsOn}</span>{/if}
        {#if session.state === 'suspended' && session.held_on?.length}<span class="held" title="what it waits on"
            >waits on {session.held_on[0].about ?? 'your decision'}{session.held_on.length > 1
              ? ` and ${session.held_on.length - 1} more`
              : ''}</span
          >{/if}
        {#if failure}<span class="fail">{failure}</span>{/if}
      </span>
    </span>
  </a>
  <span class="side">
    {#if !external}
      {#if share !== null}<span class="meter-bar" style="--meter-fill: {share}%" aria-hidden="true"><i></i></span>{/if}
      <span>{formatBudget(used, session.budget_tokens)}</span>
    {/if}
    {#if onarchive && !legacy}
      <button
        class="arch"
        type="button"
        title={session.archived_ms ? 'Put this session back on the home' : 'Put this session away'}
        onclick={() => onarchive(session)}>{session.archived_ms ? 'unarchive' : 'archive'}</button
      >
    {/if}
  </span>
</div>

<style>
  /* The link covers the gutter and the title; the spend and the archive
     button are the row's last column. */
  .line {
    grid-template-columns: minmax(0, 1fr) auto;
    padding: 0;
  }
  .row {
    display: grid;
    grid-template-columns: 52px 22px minmax(0, 1fr);
    column-gap: 10px;
    align-items: start;
    padding: 10px 0 10px 14px;
    color: inherit;
    text-decoration: none;
    min-width: 0;
  }
  .row:hover .br {
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .row > .age {
    font: 12px var(--mono);
    color: var(--dim);
    padding-top: 2px;
    white-space: nowrap;
  }
  .row > .gi {
    font: 14px/20px var(--mono);
    text-align: center;
  }
  .tone-wait .gi,
  .tone-wait .ti em {
    color: var(--wait);
  }
  .tone-run .gi,
  .tone-run .ti em {
    color: var(--acc);
  }
  .tone-ok .gi,
  .tone-ok .ti em {
    color: var(--ok);
  }
  .tone-crit .gi,
  .tone-crit .ti em,
  .fail {
    color: var(--crit);
  }
  .tone-dim .gi {
    color: var(--dim);
  }
  .body {
    min-width: 0;
    display: block;
  }
  .ti {
    display: block;
  }
  .side {
    padding: 0 14px 0 10px;
  }
  .arch {
    background: none;
    border: 0;
    color: var(--ink2);
    font: 13px var(--sans);
    padding: 6px 4px 6px 10px;
    cursor: pointer;
  }
  .arch:hover {
    color: var(--ink);
  }
  /* The owner has not been heard from: the row keeps its place but dims. */
  .line.stale {
    --tone: var(--dim);
    --tone-wash: transparent;
  }
  .line.stale .gi,
  .line.stale .ti em {
    color: var(--dim);
  }
  @media (max-width: 700px) {
    .line {
      grid-template-columns: minmax(0, 1fr);
    }
    .row {
      grid-template-columns: 40px 18px minmax(0, 1fr);
      padding: 10px 10px 0;
    }
    .side {
      grid-column: 1;
      padding: 6px 10px 10px 78px;
      margin-top: 0;
    }
  }
</style>
