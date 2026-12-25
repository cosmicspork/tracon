<script lang="ts">
  import { onMount } from 'svelte'
  import { shortHash } from '../lib/names'
  import Name from '../components/Name.svelte'
  // What the operator opens onto: a place to start work, then what is waiting
  // on them, then what is running, then what landed. The queue that used to be
  // here showed two empty boxes above a wall of ended sessions — true, and no
  // use. Starting something is the first thing on the page instead.
  import Composer from '../components/Composer.svelte'
  import ExternalAgents from '../components/ExternalAgents.svelte'
  import RemoteAgents from '../components/RemoteAgents.svelte'
  import FirstTaskGuide from '../components/FirstTaskGuide.svelte'
  import { LoadGate } from '@tracon/ui/svelte'
  import DecisionCard from '../components/DecisionCard.svelte'
  import PromotionCard from '../components/PromotionCard.svelte'
  import ScheduleRow from '../components/ScheduleRow.svelte'
  import PinOfferCard from '../components/PinOfferCard.svelte'
  import MeshMemberCard from '../components/MeshMemberCard.svelte'
  import MeshAdmitCard from '../components/MeshAdmitCard.svelte'
  import DeviceCard from '../components/DeviceCard.svelte'
  import { deviceCard, isMeshCard, meshAdmitCard } from '../lib/mesh-cards'
  import RecordWaitingCard from '../components/RecordWaitingCard.svelte'
  import TransferCard from '../components/TransferCard.svelte'
  import PausedSessionCard from '../components/PausedSessionCard.svelte'
  import ReviewCard from '../components/ReviewCard.svelte'
  import SessionRow from '../components/SessionRow.svelte'
  import SetupCard from '../components/SetupCard.svelte'
  import LaneHeader from '../components/LaneHeader.svelte'
  import { api } from '../lib/api'
  import { feed, notRunLine, NOT_RUN_SHOWN } from '../lib/allowed-outcome'
  import { attention, type Thread } from '../lib/attention'
  import { defaultChannel, rememberedChannel } from '../lib/channel'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { combineLoads, hasAnswer, loadPhase } from '../lib/load'
  import { eligibleNodes, isHeldReason, modelsForChannel } from '../lib/nodes'
  import { labs } from '../lib/labs.svelte'
  import { parsePrefill } from '../lib/prefill'
  import { router } from '../lib/router.svelte'
  import { nextUp, untilLabel } from '../lib/schedules'
  import { store } from '../lib/store.svelte'
  import type { Session, SessionStarter, WorkView } from '../lib/types'
  import { isCoordinator, nestUnder, startedUnder } from '../lib/coordinator'

  const running = $derived(store.queue.running)
  // Who started which session, so a coordinator's are listed under it.
  let starters = $state<SessionStarter[]>([])
  const coordinators = $derived(new Set(running.filter(isCoordinator).map((s) => s.id)))
  $effect(() => {
    if (coordinators.size === 0) return
    let live = true
    const read = () =>
      api
        .sessionStarters()
        .then((d) => {
          if (live) starters = d.starters
        })
        .catch(() => {})
    void read()
    const timer = setInterval(read, 10000)
    return () => {
      live = false
      clearInterval(timer)
    }
  })
  const runningRows = $derived(nestUnder(running, startedUnder(starters, coordinators)))
  // The next runs across the mesh, each on the node that keeps it.
  const scheduled = $derived(nextUp(store.schedules))
  // The home shows what landed lately; the whole history has its own screen.
  const landed = $derived(store.queue.ended.slice(0, 6))
  // One classification for the whole page, and the same one the rail counts.
  // Everything waiting is here; the lanes say who it is waiting on.
  const bay = $derived(
    attention({
      questions: store.questions,
      permissions: store.queue.waiting,
      reviews: store.queue.reviews,
      issues: store.issues,
      promotions: store.queue.promotions,
      schedules: store.schedules,
      pins: store.pins,
      records: store.records,
      transfers: store.transfers,
      sessions: store.queue.running,
      nodes: store.nodes,
      mesh: store.mesh,
      now: clock.now,
    }),
  )
  const refreshInterventions = () => void store.refreshInterventions()
  // Allowed calls that did not run, until each is opened: an operator who
  // left before the run ended learns it here as well as from the toast.
  const notRun = $derived(
    feed(
      (store.queue.failed ?? []).map((f) => ({ ...f, at_ms: f.finished_ms ?? 0 })),
      store.settled,
      store.seenOutcomes,
      NOT_RUN_SHOWN,
    ),
  )
  let notifications = $state<{ notification_id: string; attempts: { device_id: string; outcome: string }[] }[]>([])
  onMount(() => {
    const refresh = () =>
      api
        .operatorNotifications()
        .then((d) => (notifications = d.notifications))
        .catch(() => {})
    void refresh()
    const timer = setInterval(refresh, 5000)
    return () => clearInterval(timer)
  })
  // A browser can control a ready peer without configuring a local model.
  // Eligibility includes channel membership and every node readiness guard.
  const openChannels = $derived(store.channels.filter((channel) => !channel.archived))
  const memberships = $derived(Object.fromEntries(store.channels.map((channel) => [channel.name, channel.nodes])))
  const taskTargets = $derived.by(() => {
    const preferredChannel = defaultChannel({
      names: openChannels.map((channel) => channel.name),
      remembered: rememberedChannel(),
      nodeDefault: store.node?.default_channel,
      sessions: [...store.sessions.values()].filter((session) => session.node_id === store.node?.id),
    })
    return openChannels
      .flatMap((channel) =>
        eligibleNodes(store.nodes, memberships, channel.name)
          .filter((node) => modelsForChannel(node, channel.name, store.providers, channel.bindings).length > 0)
          .map((node) => ({ node, channel: channel.name })),
      )
      .sort((a, b) => {
        if (a.node.is_self !== b.node.is_self) return a.node.is_self ? -1 : 1
        const byName = a.node.name.localeCompare(b.node.name)
        if (byName !== 0) return byName
        const aPreferred = a.channel === preferredChannel
        const bPreferred = b.channel === preferredChannel
        if (aPreferred !== bPreferred) return aPreferred ? -1 : 1
        return a.channel.localeCompare(b.channel)
      })
  })
  const localTaskTargets = $derived(taskTargets.filter((target) => target.node.is_self))
  const peerTaskTargets = $derived(taskTargets.filter((target) => !target.node.is_self))
  const fallbackTarget = $derived(localTaskTargets[0] ?? peerTaskTargets[0] ?? null)
  let selectedNodeId = $state<string | null>(null)
  let selectedChannel = $state<string | null>(null)
  const selectedTarget = $derived(
    selectedNodeId !== null && selectedChannel !== null
      ? (taskTargets.find((target) => target.node.id === selectedNodeId && target.channel === selectedChannel) ?? null)
      : fallbackTarget,
  )
  const composerNodeId = $derived(selectedTarget?.node.id ?? null)
  const composerChannel = $derived(selectedTarget?.channel ?? null)
  const canCompose = $derived(taskTargets.length > 0)
  // Until these answer, no task target only means nothing is known yet: the
  // setup checklist would tell a configured node it needs setting up.
  // Providers may fail on their own (a node serving none still works), so
  // only their first answer is waited on.
  const known = $derived(
    combineLoads(store.loads.nodes, store.loads.channels, {
      loaded: store.loads.providers.loaded || store.loads.providers.error !== null,
      error: null,
    }),
  )
  const refetch = () => void store.refetch()
  function syncComposerTarget(target: { nodeId: string | null; channel: string }) {
    selectedNodeId = target.nodeId
    selectedChannel = target.nodeId === null ? null : target.channel
  }


  // Putting a session away leaves it whole; the stream carries the change
  // back, so nothing here has to guess what the list looks like afterwards.
  let busy = $state(false)
  function archive(s: Session) {
    void api.archiveSession(s.id).catch(() => store.refetch())
  }
  async function archiveAll() {
    busy = true
    try {
      await api.archiveEnded()
    } catch {
      await store.refetch()
    } finally {
      busy = false
    }
  }

  // Addressed with an item: the work screen sending a phase here to start.
  const params = $derived(new URLSearchParams(router.search))
  const itemId = $derived(params.get('item'))
  // Addressed by an app's link: its text, in the fragment, fills the form.
  const prefill = $derived(!itemId && labs.on('app-links') ? parsePrefill(router.hash) : null)
  // Nothing has run anywhere yet: the first-task card, every segment's label,
  // and the lanes' empty lines.
  const firstTask = $derived(!itemId && hasAnswer(store.loads.sessions) && store.sessions.size === 0)
  const phase = $derived<'plan' | 'execute'>(params.get('phase') === 'execute' ? 'execute' : 'plan')
  let item = $state<WorkView | null>(null)
  $effect(() => {
    const id = itemId
    if (!id) {
      item = null
      return
    }
    api
      .workItem(id)
      .then((d) => (item = d.item))
      .catch(() => (item = null))
  })
</script>

<!-- A refresh that fails once the node is known keeps the composer, and
     whatever is typed in it, under the banner. -->
{#if loadPhase(known) !== 'ready'}
  <LoadGate status={known} what="this node" onretry={refetch} retrying={store.refetching} />
{/if}
{#if known.loaded}
  {#if canCompose}
    {#if firstTask}
      <FirstTaskGuide node={store.node?.name ?? 'this node'} />
    {/if}
    {#key itemId ?? (prefill ? router.hash : null)}
      <Composer
        {item}
        {phase}
        {prefill}
        preferredNodeId={composerNodeId}
        preferredChannel={composerChannel}
        labels={firstTask}
        ontargetchange={syncComposerTarget}
      />
    {/key}
  {:else}
    <SetupCard />
  {/if}
{/if}

{#snippet card(thread: Thread)}
  {#if thread.kind === 'permission' && isMeshCard(thread.permission)}
    {#if meshAdmitCard(thread.permission)}
      <MeshAdmitCard permission={thread.permission} done={refreshInterventions} />
    {:else if deviceCard(thread.permission)}
      <DeviceCard permission={thread.permission} done={refreshInterventions} />
    {:else}
      <MeshMemberCard permission={thread.permission} done={refreshInterventions} />
    {/if}
  {:else if thread.kind === 'question' || thread.kind === 'permission' || thread.kind === 'issue'}
    <DecisionCard {thread} done={refreshInterventions} />
  {:else if thread.kind === 'review'}
    <ReviewCard review={thread.review} />
  {:else if thread.kind === 'schedule'}
    <ScheduleRow schedule={thread.schedule} runs={false} />
  {:else if thread.kind === 'pin'}
    <PinOfferCard pin={thread.pin} done={refreshInterventions} />
  {:else if thread.kind === 'record'}
    <RecordWaitingCard repo={thread.repo ?? null} setting={thread.setting ?? null} done={refreshInterventions} />
  {:else if thread.kind === 'transfer'}
    <TransferCard transfer={thread.transfer} done={refreshInterventions} />
  {:else if thread.kind === 'paused'}
    <PausedSessionCard session={thread.session} />
  {:else}
    <PromotionCard promotion={thread.promotion} />
  {/if}
{/snippet}

{#snippet lane(threads: Thread[], heading: string, empty: string | null = null)}
  {#if threads.length}
    <section>
      <LaneHeader {heading} count={threads.length} />
      <div class="rows">
        {#each threads as thread (thread.key)}
          <!-- Off the decision lane: dimmed, with why on the right. A card
               whose owner is out of reach already says so in its own
               actions column, so it is not said twice. -->
          <div class="thread" class:held={!!thread.reason}>
            {@render card(thread)}
            {#if thread.reason && !isHeldReason(thread.reason)}<span class="why">{thread.reason}</span>{/if}
          </div>
        {/each}
      </div>
    </section>
  {:else if empty !== null}
    <section>
      <LaneHeader {heading} count={0} />
      <div class="empty-line tone-none">{empty}</div>
    </section>
  {/if}
{/snippet}

<!-- A failed queue leaves the lanes below short of every permission, review
     and promotion; saying nothing would read as nothing waiting. A node that
     cannot be reached already says so above, with the same Retry. -->
{#if store.loads.queue.error !== null && loadPhase(known) === 'ready'}
  <LoadGate status={store.loads.queue} what="what is waiting on you" onretry={refetch} retrying={store.refetching} />
{/if}

{@render lane(
  bay.decisions,
  'waiting on you',
  firstTask ? 'Nothing waiting.' : null,
)}
{@render lane(bay.agent, 'with the agent')}
{@render lane(bay.external, 'outside this node')}

{#if notRun.length}
  <section>
    <LaneHeader heading="allowed, didn't run" count={notRun.length} />
    <div class="rows">
      {#each notRun as o (o.id)}
        <a class="qrow gutter tone-crit" href="/approvals/{o.id}">
          <span class="age">{formatAge(o.at_ms, clock.now)}</span>
          <span class="gi" aria-hidden="true">{ICON.failed}</span>
          <span class="ti">{notRunLine(o)}</span>
        </a>
      {/each}
    </div>
  </section>
{/if}

{#if notifications.length}
  <details class="deliveries">
    <summary>Notification delivery attempts</summary>
    <p>Delivery attempts only.</p>
    {#each notifications as notification (notification.notification_id)}
      <div class="mono"><Name id={notification.notification_id} label={shortHash(notification.notification_id)} /> · {#each notification.attempts as attempt, i (i)}{i ? ', ' : ''}<Name id={attempt.device_id} label={shortHash(attempt.device_id)} />: {attempt.outcome}{:else}no matching live device{/each}</div>
    {/each}
  </details>
{/if}

{#if running.length}
  <section>
    <LaneHeader heading="running" count={running.length} />
    <div class="rows">
      {#each runningRows as { row: s, depth } (s.id)}
        {#if depth}
          <div class="under"><SessionRow session={s} /></div>
        {:else}
          <SessionRow session={s} />
        {/if}
      {/each}
    </div>
  </section>
{:else if firstTask}
  <section>
    <LaneHeader heading="running" count={0} />
    <div class="empty-line tone-none">
      Nothing running.
    </div>
  </section>
{/if}

<ExternalAgents />

<RemoteAgents />

{#if scheduled.length}
  <section>
    <LaneHeader
      heading="scheduled"
      count={scheduled.length}
      hint={`next: ${untilLabel(scheduled[0].next_due_ms ?? clock.now, clock.now)} on ${scheduled[0].node_name ?? 'this node'}`}
    >
      {#snippet aside()}
        <a class="lnk" href="/schedules">all schedules</a>
      {/snippet}
    </LaneHeader>
    <div class="rows">
      {#each scheduled as s (s.id)}
        <ScheduleRow schedule={s} runs={false} />
      {/each}
    </div>
  </section>
{/if}

{#if landed.length}
  <section>
    <LaneHeader heading="landed recently" count={landed.length}>
      {#snippet aside()}
        <button class="lnk" onclick={archiveAll} disabled={busy}>{busy ? 'Archiving…' : 'archive all'}</button>
        <a class="lnk" href="/sessions">all sessions</a>
        <a class="lnk" href="/reviews">all reviews</a>
      {/snippet}
    </LaneHeader>
    <div class="rows">
      {#each landed as s (s.id)}
        <SessionRow session={s} onarchive={archive} />
      {/each}
    </div>
  </section>
{/if}

<style>
  /* A session a coordinator started, under the coordinator. */
  .under {
    margin-left: 20px;
    padding-left: 10px;
    border-left: 2px solid var(--rule);
  }
  .rows {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-width: 0;
  }
  /* A thread off the decision lane keeps its card and says why it is there;
     nothing is hidden to make the count smaller. */
  .thread {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
  }
  .thread.held > :global(:first-child) {
    opacity: 0.62;
  }
  .thread .why {
    font: 12px var(--sans);
    color: var(--ink2);
    text-align: right;
    padding: 3px 14px 0;
  }
  .empty-line {
    font: 12.5px var(--sans);
    color: var(--dim);
    padding: 10px 14px;
    border-radius: 0 6px 6px 0;
  }
</style>
