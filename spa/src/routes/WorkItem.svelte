<script lang="ts">
  import { Banner, Empty, SectionHeader } from '@tracon/ui/svelte'
  import Name from '../components/Name.svelte'
  import PlanLink from '../components/PlanLink.svelte'
  import WorkLinksRow from '../components/WorkLinksRow.svelte'
  import { api } from '../lib/api'
  import { autogrow } from '../lib/autogrow'
  import { clock } from '../lib/clock.svelte'
  import { attemptState, executeFrom, reviewTone } from '../lib/workLinks'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { nameOf } from '../lib/names'
  import { sessionIcon, sessionTone } from '../lib/tone'
  import { requestName } from '../lib/verdicts'
  import { isNotFound } from '../lib/load'
  import { renderMessage } from '../lib/markdown'
  import { router } from '../lib/router.svelte'
  import { store } from '../lib/store.svelte'
  import type { Project, Session, WorkLinks, WorkView } from '../lib/types'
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
  // What the task is linked to: its sessions, their reviews and requests,
  // and the branch, read by the links row.
  let links = $state<WorkLinks | null>(null)

  const levels = $derived(store.node?.work?.priority_levels ?? [])

  async function load() {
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
  const head = $derived(item ? { ...workTone(item, false), word: workLabel(item) } : { tone: 'none', icon: ICON.plan_update, word: '' })
  const reviews = $derived(links ? [...links.reviews].sort((a, b) => a.created_ms - b.created_ms) : [])
  // Execute carries on from the last session's workspace when there is one.
  const from = $derived(executeFrom(links))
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
  /** Close the task, whatever its state: the item closes, and any session holding it ends. */
  function close() {
    return act(() => api.closeTask(id))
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
  /** Execute from the last session's workspace: the node executes the plan it
   *  wrote, or carries the work on where it stopped. */
  function execute() {
    if (!from) return
    const session = from
    return act(async () => {
      const started = await api.continueSession(session)
      router.go(`/sessions/${started.id}`)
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

    <WorkLinksRow itemId={id} stamp={`${item.updated_ms}`} bind:links />

    <dl class="kv facts">
      <dt>Priority</dt>
      <dd>{priorityLabel(item.priority, levels)}{levels.length ? '' : ' · higher runs first'}</dd>
      <dt>Project</dt>
      <dd>{projectName(item, projects) ?? 'none'}</dd>
      <dt>Plan</dt>
      <dd>
        {#if item.phase_plan_slug}<PlanLink channel={item.channel} slug={item.phase_plan_slug} />{:else}none yet · a plan session writes it{/if}
      </dd>
      {#if links?.branch}
        <dt>Branch</dt>
        <dd>{links.branch}</dd>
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

    {#if links?.sessions.length}
      <section class="lane">
        <SectionHeader variant="pill" detail={links.sessions.length}>sessions</SectionHeader>
        {#each links.sessions as s (s.id)}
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
          <div class="qrow gutter tone-{reviewTone(r.state)}">
            <span class="age">{formatAge(r.created_ms, clock.now)}</span>
            <span class="gi" aria-hidden="true">{ICON.pull_request}</span>
            <div>
              <div class="ti"><em>{r.state.replaceAll('_', ' ')}</em>{r.title}</div>
              {#if r.url}
                <div class="qrow-meta">
                  <a href={r.url} target="_blank" rel="noopener">{requestName(r.url) ?? 'Pull request'}</a>{#if r.forge_state}<span>{r.forge_state}</span>{/if}
                </div>
              {/if}
            </div>
            <span class="side"><a class="lnk" href="/reviews/{r.id}">Review</a></span>
          </div>
        {/each}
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

    {#if error}
      <Banner tone="crit" icon={ICON.failed} role="alert"><strong>Refused</strong> {error}</Banner>
    {/if}

    <!-- A fixed set: Plan (again), Execute, then Close and Delete at the right. -->
    <div class="actbar">
      {#if item.state === 'open'}
        {#if ws === 'insession' && item.session_id}
          <a class="btn p" href="/sessions/{item.session_id}">Open session</a>
        {:else}
          <a class="btn" class:p={!item.phase_plan_slug} href="/?item={item.id}&phase=plan">{item.phase_plan_slug ? 'Plan again' : 'Plan'}</a>
          {#if from}
            <button class="btn" class:p={!!item.phase_plan_slug} disabled={busy} onclick={execute}
              title="from {nameOf('session', from)}'s workspace">Execute</button
            >
          {:else if item.phase_plan_slug}
            <a class="btn p" href="/?item={item.id}&phase=execute">Execute</a>
          {:else}
            <button class="btn" disabled title="needs a plan">Execute · needs a plan</button>
          {/if}
        {/if}
      {/if}
      <span class="sp"></span>
      <span class="lnks">
        {#if item.state === 'open'}
          <button class="lnk d" onclick={close} disabled={busy}>Close</button>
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
