<script lang="ts">
  import { Banner, Empty, Row, SectionHeader } from '@tracon/ui/svelte'
  import Name from '../components/Name.svelte'
  import PlanLink from '../components/PlanLink.svelte'
  import { api } from '../lib/api'
  import { autogrow } from '../lib/autogrow'
  import { clock } from '../lib/clock.svelte'
  import { acceptOffer, attemptState, closeOffer, nextLook, reviewTone, verbs } from '../lib/continuation'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { nameOf } from '../lib/names'
  import { sessionIcon, sessionTone } from '../lib/tone'
  import { publishedChange, requestName } from '../lib/verdicts'
  import { isNotFound } from '../lib/load'
  import { renderMessage } from '../lib/markdown'
  import { router } from '../lib/router.svelte'
  import { store } from '../lib/store.svelte'
  import type { Continuation, Project, Session, WorkView } from '../lib/types'
  import {
    pickableProjects,
    priorityLabel,
    projectLabel,
    projectName,
    landingLine,
    taskName,
    workLabel,
    workState,
    workTone,
  } from '../lib/work'

  let { id }: { id: string } = $props()

  let item = $state<WorkView | null>(null)
  let discovered = $state<{ id: string; title: string; state: string }[]>([])
  let titles = $state<Map<string, string>>(new Map())
  // Each listed dependency says itself why it still blocks; only a cycle,
  // which belongs to no one of them, is said after the list.
  const blockers = $derived(item?.readiness.state === 'blocked' ? item.readiness.by : [])
  const blocking = $derived(
    new Map(blockers.flatMap((b) => (b.kind === 'cycle' ? [] : [[b.id, b.kind === 'open' ? 'open' : 'not seen on this node'] as const]))),
  )
  const cycle = $derived(blockers.some((b) => b.kind === 'cycle'))
  let error = $state<string | null>(null)
  let loaded = $state(false)
  /** The last read failed for a reason other than the item not being there. */
  let failed = $state(false)
  let busy = $state(false)
  let depInput = $state('')
  let projects = $state<Project[]>([])
  let editing = $state(false)
  let confirmingDelete = $state(false)
  let draft = $state({ title: '', body: '', priority: '', project: '' })
  // Where the work stands (`/continuation`): its attempts, reviews, what to
  // do next and the verbs for it. Read beside the item.
  let cont = $state<Continuation | null>(null)
  let contError = $state<string | null>(null)
  let mode = $state<'' | 'approach' | 'abandon'>('')
  let approach = $state('')
  let reason = $state('')
  let showDecided = $state(false)

  const levels = $derived(store.node?.work?.priority_levels ?? [])

  async function loadContinuation() {
    try {
      cont = await api.workContinuation(id)
      contError = null
    } catch (e) {
      contError = e instanceof Error ? e.message : String(e)
    }
  }

  async function load() {
    void loadContinuation()
    try {
      const d = await api.workItem(id)
      failed = false
      item = d.item
      discovered = d.discovered
      if (d.item) {
        const [all, known] = await Promise.all([
          api.work(d.item.channel),
          api.projects(d.item.channel).catch(() => ({ projects: [] as Project[] })),
        ])
        titles = new Map(all.items.map((i) => [i.id, i.title]))
        projects = known.projects
      }
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
      failed = !isNotFound(e)
    } finally {
      loaded = true
    }
  }
  $effect(() => {
    void id
    void store.workVersion
    void load()
  })

  const ws = $derived(item ? workState(item) : 'ready')
  // The head reads the continuation as well as the item: a session waiting
  // on the operator, or a last attempt that failed, says so.
  const head = $derived.by(() => {
    if (!item) return { tone: 'none', icon: ICON.plan_update, word: '' }
    if (item.state === 'open' && cont && (cont.next.kind === 'answer' || cont.next.kind === 'resume'))
      return { tone: 'wait', icon: ICON.waiting, word: 'Waiting on you' }
    if (item.state === 'open' && cont?.next.kind === 'change_approach') return { tone: 'crit', icon: ICON.failed, word: 'Failed' }
    return { ...workTone(item, false), word: workLabel(item) }
  })
  const next = $derived(cont ? nextLook(cont.next.kind) : null)
  const can = $derived(cont ? verbs(cont) : { continue: false, changeApproach: false, abandon: false })
  const closing = $derived(cont?.next.kind === 'close' ? closeOffer(cont) : null)
  const accepting = $derived(cont ? acceptOffer(cont) : null)
  const reviews = $derived(cont ? [...cont.evidence.reviews].sort((a, b) => a.created_ms - b.created_ms) : [])
  // One primary action at a time: what the continuation says comes next,
  // else what the task's state offers. An open form's submit is the primary
  // while it is open.
  const primary = $derived.by(() => {
    if (mode === 'approach') return null
    if (accepting?.prominent) return 'accept'
    if (closing) return 'close'
    if (can.continue) return 'continue'
    if (can.changeApproach) return 'approach'
    if (ws === 'ready') return item?.phase_plan_slug ? 'execute' : 'plan'
    if (ws === 'insession') return 'session'
    return null
  })
  const parent = $derived(item?.discovered_from ? titles.get(item.discovered_from) : undefined)

  async function act(f: () => Promise<unknown>) {
    busy = true
    error = null
    try {
      await f()
      await load()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
  /** Close the task: the item closes, and any session holding it ends. */
  function close() {
    return act(() => api.closeTask(id))
  }
  /** Whether the task ends at its change's merge or waits for the operator's acceptance. */
  function setAcceptance(acceptance: 'merge' | 'operator') {
    return act(() => api.putWork(id, { acceptance }))
  }
  function reopen() {
    return act(() => api.putWork(id, { state: 'open' }))
  }
  function addDep() {
    const dep = depInput.trim()
    if (!dep || !item) return
    const full = [...titles.keys()].find((k) => k.startsWith(dep)) ?? dep
    return act(async () => {
      await api.putWork(id, { deps: [...item!.deps, full] })
      depInput = ''
    })
  }
  function dropDep(dep: string) {
    return act(() => api.putWork(id, { deps: item!.deps.filter((d) => d !== dep) }))
  }
  function carryOn(withApproach: boolean) {
    const from = cont?.actions.continue_from
    if (!from) return
    return act(async () => {
      const started = await api.carryOn({ session_id: from, approach: withApproach ? approach.trim() : undefined })
      router.go(`/sessions/${started.id}`)
    })
  }
  function accept() {
    if (!accepting) return
    const candidate = accepting.candidate
    return act(() => api.acceptTask(id, candidate))
  }
  function abandon() {
    return act(async () => {
      await api.abandonWork({ item_id: id, reason: reason.trim() })
      mode = ''
      reason = ''
    })
  }
  function remove() {
    return act(async () => {
      await api.deleteWork(id)
      router.go('/tasks')
    })
  }
  function edit() {
    if (!item) return
    draft = {
      title: item.title,
      body: item.body,
      priority: String(item.priority),
      project: item.project_id ?? '',
    }
    confirmingDelete = false
    editing = true
  }
  const draftPriority = $derived(Number(draft.priority))
  const draftValid = $derived(draft.title.trim() !== '' && draft.priority.trim() !== '' && Number.isInteger(draftPriority))
  function save() {
    if (!item || !draftValid) return
    const patch: Parameters<typeof api.putWork>[1] = {}
    if (draft.title.trim() !== item.title) patch.title = draft.title.trim()
    if (draft.body.trim() !== item.body) patch.body = draft.body
    if (draftPriority !== item.priority) patch.priority = draftPriority
    if ((draft.project || null) !== item.project_id) patch.project_id = draft.project || null
    return act(async () => {
      if (Object.keys(patch).length) await api.putWork(id, patch)
      editing = false
    })
  }
</script>

{#if !loaded}
  <Empty loading>Loading…</Empty>
{:else if !item && failed}
  <Banner tone="crit" icon={ICON.failed} role="alert">
    <strong>Could not load this task</strong> {error}
    {#snippet action()}<button class="lnk" onclick={() => { error = null; void load() }}>Retry</button>{/snippet}
  </Banner>
{:else if !item}
  <Banner tone="dim" icon={ICON.closed}><strong>Not found</strong> {error ?? `no task ${taskName(id)}`}</Banner>
{:else}
  <div class="page">
    <a class="lnk back" href="/tasks">‹ Tasks</a>
    <div class="qrow gutter tone-{head.tone} head">
      <span class="age">{formatAge(item.created_ms, clock.now)}</span>
      <span class="gi" aria-hidden="true">{head.icon}</span>
      <div>
        <h1 class="ti"><em>{head.word}</em>{item.title}</h1>
        <div class="qrow-meta"><span><Name kind="task" id={item.id} /></span><span>{item.channel}</span><span>added {formatAge(item.created_ms, clock.now)} ago</span></div>
      </div>
    </div>

    {#if cont && next}
      <Banner tone={next.tone} icon={next.icon}>
        <strong>{cont.next.kind === 'done' ? 'Done' : 'Next'}</strong> {cont.next.text}
        {#snippet action()}
          {#if cont?.next.session_id && ['watch', 'answer', 'resume'].includes(cont.next.kind)}<a class="lnk" href="/sessions/{cont.next.session_id}">Open</a>{/if}
        {/snippet}
        {#snippet more()}
          {#if cont?.blockers.length}<span class="note">In the way · {cont.blockers.join(' · ')}</span>{/if}
        {/snippet}
      </Banner>
    {:else if contError}
      <Banner tone="dim" icon={ICON.closed}>Where this work stands could not be read <b>· {contError}</b></Banner>
    {/if}

    <dl class="kv facts">
      <dt>Priority</dt>
      <dd>{priorityLabel(item.priority, levels)}{levels.length ? '' : ' · higher runs first'}</dd>
      <dt>Project</dt>
      <dd>{projectName(item, projects) ?? 'none'}</dd>
      <dt>Plan</dt>
      <dd>
        {#if item.phase_plan_slug}<PlanLink channel={item.channel} slug={item.phase_plan_slug} />{:else}none yet · a plan session writes it{/if}
      </dd>
      {#if cont?.workspace?.branch}
        <dt>Branch</dt>
        <dd>{cont.workspace.branch}</dd>
      {/if}
      <dt>Waits on</dt>
      <dd>
        {#if item.deps.length === 0}nothing{:else}
          {#each item.deps as d (d)}
            <span class="dep"
              ><Name kind="task" id={d} href="/tasks/{d}" />{#if titles.has(d)}<span>{titles.get(d)}</span>{/if}{#if blocking.has(d)}<span class="q">· {blocking.get(d)}</span>{/if}{#if item.state === 'open'}<button
                  class="lnk d"
                  onclick={() => dropDep(d)}
                  disabled={busy}
                  aria-label="Remove {taskName(d)}">Remove</button
                >{/if}</span
            >
          {/each}
        {/if}
        {#if cycle}<span class="dep q">part of a dependency cycle</span>{/if}
        {#if item.state === 'open'}
          <div class="depadd">
            <input
              class="input mono"
              placeholder="add a dependency by name or id prefix"
              aria-label="Add a dependency"
              bind:value={depInput}
              onkeydown={(e) => e.key === 'Enter' && addDep()}
            />
            <button class="btn" onclick={addDep} disabled={busy || !depInput.trim()}>Add</button>
          </div>
        {/if}
      </dd>
      <dt>Ends</dt>
      <dd>
        {item.acceptance === 'operator' ? 'once you accept its merged change' : 'when its change merges'}
        {#if item.state === 'open'}
          <button class="lnk" disabled={busy} onclick={() => setAcceptance(item!.acceptance === 'operator' ? 'merge' : 'operator')}
            >{item.acceptance === 'operator' ? 'End at merge' : 'Require my acceptance'}</button
          >
        {/if}
      </dd>
      {#if item.change_url}
        <dt>Change</dt>
        <dd>
          <a href={item.change_url} target="_blank" rel="noopener">{item.change_url}</a>
          {` · ${landingLine(item) ?? item.change_state ?? 'published'}`}
        </dd>
      {/if}
      {#if item.discovered_from}
        <dt>Discovered from</dt>
        <dd><Name kind="task" id={item.discovered_from} href="/tasks/{item.discovered_from}" />{parent ? ` ${parent}` : ''}{#if item.discovered_by_session}{' · by '}<Name kind="session" id={item.discovered_by_session} href="/sessions/{item.discovered_by_session}" />{/if}{#if item.discovered_by_lane}{` · by lane ${item.discovered_by_lane}`}{/if}</dd>
      {:else if item.discovered_by_lane}
        <dt>Discovered by</dt>
        <dd>lane {item.discovered_by_lane} · a harness you run yourself</dd>
      {/if}
      {#if item.origin_plugin}
        <dt>Origin</dt>
        <dd>Created by plugin <code>{item.origin_plugin}</code>{#if item.origin_ref}{` · ${item.origin_ref}`}{/if}</dd>
      {/if}
      {#if item.closed_by_session}
        <dt>Closed</dt>
        <dd>by <Name kind="session" id={item.closed_by_session} href="/sessions/{item.closed_by_session}" /> · {formatAge(item.updated_ms, clock.now)} ago</dd>
      {/if}
    </dl>

    {#if editing}
      <form class="card on-s1" onsubmit={(e) => (e.preventDefault(), save())}>
        <div class="chead"><b>Edit task</b></div>
        <label class="field">
          <span>Title</span>
          <input class="input" bind:value={draft.title} />
        </label>
        <label class="field">
          <span>Requirements</span>
          <textarea class="input mono grow edit-body" bind:value={draft.body} use:autogrow={draft.body} spellcheck="true"></textarea>
        </label>
        <div class="frow">
          <label class="field">
            <span>Priority</span>
            {#if levels.length}
              <select class="select" bind:value={draft.priority}>
                {#each levels as l (l.value)}<option value={String(l.value)}>{l.name}</option>{/each}
                {#if !levels.some((l) => String(l.value) === draft.priority)}<option value={draft.priority}>{draft.priority}</option>{/if}
              </select>
            {:else}
              <input class="input mono num" bind:value={draft.priority} inputmode="numeric" pattern="-?[0-9]*" />
            {/if}
          </label>
          <label class="field">
            <span>Project</span>
            <select class="select" bind:value={draft.project}>
              <option value="">No project</option>
              {#each pickableProjects(projects, item.project_id) as p (p.id)}<option value={p.id}>{projectLabel(p, projects)}</option>{/each}
              {#if draft.project && !projects.some((p) => p.id === draft.project)}<option value={draft.project}>unlisted project</option>{/if}
            </select>
          </label>
          <button class="btn" type="submit" disabled={busy || !draftValid}>Save</button>
          <button class="lnk" type="button" onclick={() => (editing = false)} disabled={busy}>Cancel</button>
        </div>
      </form>
    {:else}
      <section class="card">
        <div class="chead"><b>Requirements</b><span class="acts"><button class="lnk" onclick={edit} disabled={busy}>Edit</button></span></div>
        {#if item.body.trim()}
          <div class="md">{@html renderMessage(item.body)}</div>
        {:else}
          <p class="note">no requirements yet</p>
        {/if}
      </section>
    {/if}

    {#if cont?.attempts.length}
      <section class="lane">
        <SectionHeader variant="pill" detail={cont.attempts.length} hint="oldest first">sessions</SectionHeader>
        {#each cont.attempts as s (s.id)}
          {@const look = s as unknown as Pick<Session, 'state' | 'end_reason' | 'phase'>}
          <a class="qrow gutter tone-{sessionTone(look)}" href="/sessions/{s.id}">
            <span class="age">{formatAge(s.created_ms, clock.now)}</span>
            <span class="gi" aria-hidden="true">{sessionIcon(look)}</span>
            <div><div class="ti"><em>{attemptState(s)}</em>{s.phase}<span class="sid">{nameOf('session', s.id)}</span></div></div>
          </a>
        {/each}
      </section>
    {/if}

    {#if reviews.length}
      <section class="lane">
        <SectionHeader variant="pill" detail={reviews.length}>reviews</SectionHeader>
        {#each reviews as r (r.id)}
          {@const change = publishedChange(r.publish_result)}
          <div class="qrow gutter tone-{reviewTone(r.state)}">
            <span class="age">{formatAge(r.created_ms, clock.now)}</span>
            <span class="gi" aria-hidden="true">{ICON.pull_request}</span>
            <div>
              <div class="ti"><em>{r.state.replaceAll('_', ' ')}</em>{r.title}</div>
              {#if change}
                <div class="qrow-meta">
                  <a href={change.url} target="_blank" rel="noopener">{requestName(change.url) ?? 'Pull request'}</a>{#if r.forge_state}<span>{r.forge_state}</span>{/if}
                </div>
              {/if}
            </div>
            <span class="side"><a class="lnk" href="/reviews/{r.id}">Review</a></span>
          </div>
        {/each}
      </section>
    {/if}

    {#if cont?.decisions.answered.length}
      <section class="lane">
        <SectionHeader variant="pill" detail={cont.decisions.answered.length}>
          decided
          {#snippet aside()}<button class="lnk" aria-expanded={showDecided} onclick={() => (showDecided = !showDecided)}>{showDecided ? 'hide' : 'show'}</button>{/snippet}
        </SectionHeader>
        {#if showDecided}
          {#each cont.decisions.answered as d (`${d.kind}-${d.session_id}-${d.at_ms}-${d.asked}`)}
            <Row><span class="dq"><span class="q">{d.asked}</span><span class="arr">→</span>{d.answer.replaceAll('_', ' ')}</span></Row>
          {/each}
        {/if}
      </section>
    {/if}

    {#if discovered.length}
      <section class="lane">
        <SectionHeader variant="pill" detail={discovered.length}>discovered from this task</SectionHeader>
        {#each discovered as d (d.id)}
          <a class="qrow gutter tone-{d.state === 'closed' ? 'ok' : 'none'}" href="/tasks/{d.id}" title={d.id}>
            <span class="age"></span>
            <span class="gi" aria-hidden="true">{d.state === 'closed' ? ICON.merged : ICON.plan_update}</span>
            <div><div class="ti"><em>{d.state === 'closed' ? 'Closed' : 'Open'}</em>{d.title}</div></div>
          </a>
        {/each}
      </section>
    {/if}

    {#if mode === 'approach'}
      <section class="card on-s1">
        <label class="field">
          <span>New approach</span>
          <textarea
            class="input grow prose"
            bind:value={approach}
            use:autogrow={approach}
            placeholder="How the next session should go about it instead"
            aria-label="New approach"
          ></textarea>
          {#if cont?.actions.continue_from}<small>Handed to the next session, which carries on from {nameOf('session', cont.actions.continue_from)}'s workspace.</small>{/if}
        </label>
        <div class="frow">
          <button class="btn p" disabled={busy || !approach.trim()} onclick={() => carryOn(true)}>Continue this way</button>
          <button class="lnk" onclick={() => (mode = '')}>Cancel</button>
        </div>
      </section>
    {:else if mode === 'abandon'}
      <section class="card on-s1">
        <label class="field">
          <span>Why (optional)</span>
          <input class="input" bind:value={reason} aria-label="Why it is abandoned" />
        </label>
        <div class="frow">
          <button class="btn" disabled={busy} onclick={abandon}>Close the task</button>
          <button class="lnk" onclick={() => (mode = '')}>Cancel</button>
        </div>
      </section>
    {/if}

    {#if error}
      <Banner tone="crit" icon={ICON.failed} role="alert"><strong>Refused</strong> {error}</Banner>
    {/if}

    <div class="actbar">
      {#if accepting}
        <button class="btn" class:p={primary === 'accept'} disabled={busy} onclick={accept} title={accepting.text}>Accept</button>
      {/if}
      {#if closing}
        <button class="btn" class:p={primary === 'close'} disabled={busy} onclick={close}>Close task</button>
      {/if}
      {#if can.continue}
        <button class="btn" class:p={primary === 'continue'} disabled={busy} onclick={() => carryOn(false)}>Continue</button>
      {/if}
      {#if can.changeApproach && mode !== 'approach'}
        <button class="btn" class:p={primary === 'approach'} disabled={busy} onclick={() => (mode = 'approach')}>Change approach</button>
      {/if}
      {#if item.state === 'open' && ws === 'ready'}
        {#if item.phase_plan_slug}
          <a class="btn" class:p={primary === 'execute'} href="/?item={item.id}&phase=execute">Execute</a>
          <a class="btn" href="/?item={item.id}&phase=plan">Plan again</a>
        {:else}
          <a class="btn" class:p={primary === 'plan'} href="/?item={item.id}&phase=plan">Plan</a>
          <button class="btn" disabled title="needs a plan">Execute · needs a plan</button>
        {/if}
      {:else if item.state === 'open' && ws === 'insession' && item.session_id}
        <a class="btn" class:p={primary === 'session'} href="/sessions/{item.session_id}">Open session</a>
      {/if}
      <span class="sp"></span>
      <span class="lnks">
        {#if item.state === 'open'}
          {#if can.abandon && mode !== 'abandon'}<button class="lnk d" disabled={busy} onclick={() => (mode = 'abandon')}>Abandon</button>{/if}
          {#if !closing}<button class="lnk d" onclick={close} disabled={busy}>Close task</button>{/if}
          {#if confirmingDelete}
            <span class="confirm"
              >Delete this task for good? <button class="btn d" onclick={remove} disabled={busy}>Delete</button>
              <button class="lnk" onclick={() => (confirmingDelete = false)} disabled={busy}>Keep it</button></span
            >
          {:else}
            <button class="lnk d" onclick={() => (confirmingDelete = true)} disabled={busy}>Delete</button>
          {/if}
        {:else}
          <button class="lnk" onclick={reopen} disabled={busy}>Reopen</button>
        {/if}
      </span>
    </div>
  </div>
{/if}

<style>
  .page {
    display: grid;
    gap: 14px;
    min-width: 0;
  }
  .back {
    justify-self: start;
  }
  /* The list's row, grown to the page. */
  .head {
    padding: 12px 14px;
    align-items: center;
  }
  .head .ti {
    margin: 0;
    white-space: normal;
    overflow-wrap: anywhere;
    font: 500 15px/21px var(--sans);
  }
  .facts .lnk {
    font-size: 12.5px;
    margin-left: 10px;
    padding: 0;
  }
  .facts a {
    color: var(--acc);
  }
  .dep {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 8px;
    align-items: baseline;
  }
  .q {
    color: var(--dim);
  }
  .depadd {
    display: flex;
    gap: 8px;
    margin-top: 6px;
    max-width: 460px;
  }
  .depadd .input {
    flex: 1;
  }
  .lane {
    display: grid;
    gap: 4px;
  }
  .frow {
    display: flex;
    flex-wrap: wrap;
    gap: 10px 14px;
    align-items: end;
  }
  .frow .field {
    min-width: 160px;
  }
  .frow .num {
    width: 80px;
  }
  .edit-body {
    width: 100%;
    --chrome: 260px;
  }
  .prose {
    width: 100%;
    font: 13.5px/1.5 var(--sans);
  }
  .dq {
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .dq .q {
    color: var(--ink2);
  }
  .arr {
    color: var(--dim);
    margin: 0 6px;
  }
  /* One action bar, last, as on an approval. */
  .actbar {
    display: flex;
    flex-wrap: wrap;
    gap: 10px 12px;
    align-items: center;
    border-top: 1px solid var(--rule);
    padding-top: 14px;
  }
  .actbar .sp {
    flex: 1;
  }
  .actbar .lnks {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 18px;
    align-items: center;
  }
  .confirm {
    display: inline-flex;
    flex-wrap: wrap;
    gap: 8px 12px;
    align-items: center;
    color: var(--crit);
    font: 13px var(--sans);
  }
  .md {
    max-width: 75ch;
    overflow-wrap: anywhere;
    font-size: 14px;
  }
  .md > :global(:first-child) {
    margin-top: 0;
  }
  .md > :global(:last-child) {
    margin-bottom: 0;
  }
  .md :global(p),
  .md :global(ul),
  .md :global(ol),
  .md :global(pre),
  .md :global(blockquote) {
    margin: 4px 0;
  }
  .md :global(ul),
  .md :global(ol) {
    padding-left: 2.5ch;
  }
  .md :global(h1),
  .md :global(h2),
  .md :global(h3),
  .md :global(h4) {
    margin: 0.7em 0 0.2em;
    font-size: 1em;
    font-weight: 600;
    color: var(--ink);
  }
  .md :global(code) {
    font: 0.9em var(--mono);
    background: var(--s2);
    border-radius: 3px;
    padding: 0 3px;
  }
  .md :global(pre) {
    background: var(--s2);
    border-radius: 4px;
    padding: 8px 10px;
    overflow-x: auto;
  }
  .md :global(pre code) {
    background: none;
    padding: 0;
    overflow-wrap: normal;
  }
  .md :global(blockquote) {
    border-left: 2px solid var(--rule);
    padding-left: 1.5ch;
  }
  .md :global(a) {
    color: var(--acc);
  }
  .md :global(.no-fetch) {
    color: var(--dim);
  }
  @media (max-width: 700px) {
    .actbar .sp {
      display: none;
    }
    .actbar .lnks {
      width: 100%;
    }
    .depadd {
      max-width: none;
    }
    .depadd .input {
      font-size: 16px;
    }
  }
</style>
