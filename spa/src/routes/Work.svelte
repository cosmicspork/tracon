<script lang="ts">
  import { Banner, Empty, LoadGate, SectionHeader, Segmented } from '@tracon/ui/svelte'
  import WorkRow from '../components/WorkRow.svelte'
  import { api } from '../lib/api'
  import { autogrow } from '../lib/autogrow'
  import { defaultChannel, rememberChannel, rememberedChannel } from '../lib/channel'
  import { ICON } from '../lib/icons'
  import { hasAnswer } from '../lib/load'
  import { Loader } from '../lib/loader.svelte'
  import { router } from '../lib/router.svelte'
  import { tasksSearch, tasksView } from '../lib/routes'
  import { store } from '../lib/store.svelte'
  import type { Project, WorkView } from '../lib/types'
  import {
    inProject,
    matches,
    projectName,
    pickableProjects,
    projectLabel,
    projectTabs,
    rememberedProject,
    rememberProject,
    workState,
  } from '../lib/work'

  let channel = $state<string>('')
  const work = new Loader<WorkView[]>()
  let projects = $state<Project[]>([])
  let error = $state<string | null>(null)
  let adding = $state(false)
  let title = $state('')
  let body = $state('')
  let newProject = $state('')
  let busy = $state(false)
  let showClosed = $state(false)

  const levels = $derived(store.node?.work?.priority_levels ?? [])
  const defaultPriority = $derived(store.node?.work?.default_priority ?? 0)
  let priority = $state<string | null>(null)

  const channels = $derived(store.channels.filter((c) => !c.archived).map((c) => c.name))
  $effect(() => {
    if (!channel && channels.length)
      channel = defaultChannel({
        names: channels,
        remembered: rememberedChannel(),
        nodeDefault: store.node?.default_channel,
      })
  })
  $effect(() => {
    void store.workVersion
    void store.sessions
    if (!channel) return
    const name = channel
    work.load(name, () => api.work(name).then((d) => d.items))
    api
      .projects(name)
      .then((d) => {
        if (channel === name) projects = d.projects
      })
      .catch(() => {
        // Names are a nicety: without them a project is shown by its id.
      })
  })
  // No channel yet is the channel list still loading; once it has answered
  // with none, there is simply no work.
  const status = $derived(channel ? work : store.loads.channels)
  const shown = $derived(hasAnswer(status))
  const retry = () => (channel ? work.retry() : void store.refetch())

  const items = $derived(work.value ?? [])
  const view = $derived(tasksView(router.search))
  const tabs = $derived(projectTabs(items, projects, view.project))
  const pickable = $derived(pickableProjects(projects))
  // Only worth tabs once some item belongs to a project.
  const tabbed = $derived(tabs.some((t) => t.key !== 'all' && t.key !== 'none'))
  const tab = $derived(tabs.some((t) => t.key === view.project) ? view.project : 'all')

  // Back where the operator left this channel, unless the address says otherwise.
  let restored = ''
  $effect(() => {
    if (!channel || !shown || restored === channel) return
    restored = channel
    if (view.project !== 'all') return
    const kept = rememberedProject(channel)
    if (kept && tabs.some((t) => t.key === kept)) show({ ...view, project: kept }, true)
  })

  function show(next: { project: string; q: string }, replace = false) {
    const path = `/tasks${tasksSearch(next)}`
    if (replace) router.replace(path)
    else router.go(path)
  }

  function pick(key: string) {
    rememberProject(channel, key)
    show({ ...view, project: key })
  }

  const visible = $derived(items.filter((i) => inProject(i, tab) && matches(i, view.q)))
  const filtering = $derived(tab !== 'all' || view.q.trim() !== '')
  const titles = $derived(new Map(items.map((i) => [i.id, i.title])))
  const ready = $derived(visible.filter((i) => workState(i) === 'ready'))
  const blocked = $derived(visible.filter((i) => workState(i) === 'blocked'))
  const inSession = $derived(visible.filter((i) => workState(i) === 'insession'))
  // Published and not yet merged, or merged and waiting on the operator's acceptance.
  const published = $derived(visible.filter((i) => workState(i) === 'published'))
  const closed = $derived(visible.filter((i) => workState(i) === 'closed'))
  const openCount = $derived(items.filter((i) => workState(i) !== 'closed').length)
  const closedCount = $derived(items.length - openCount)
  // On All, a row says its project only when there is more than one to tell apart.
  const mixed = $derived(tabs.filter((t) => t.key !== 'all').length > 1)
  const label = (v: WorkView) => (tab === 'all' && mixed ? projectName(v, projects) : null)

  function openForm() {
    adding = true
    newProject = tab !== 'all' && tab !== 'none' && pickable.some((p) => p.id === tab) ? tab : ''
    priority = null
  }

  async function add(e: SubmitEvent) {
    e.preventDefault()
    if (!title.trim()) return
    busy = true
    error = null
    try {
      const chosen = priority === null || priority.trim() === '' ? undefined : Number(priority)
      const item = await api.addWork({
        channel,
        title: title.trim(),
        body: body.trim(),
        ...(chosen === undefined || Number.isNaN(chosen) ? {} : { priority: chosen }),
        ...(newProject ? { project_id: newProject } : {}),
      })
      title = ''
      body = ''
      adding = false
      router.go(`/tasks/${item.id}`)
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

<div class="page">
  <div class="phead">
    <h1 class="h4">
      Tasks
      <b>{shown && channel ? `${openCount} open on ${channel}${closedCount ? ` · ${closedCount} closed` : ''}` : `on ${channel || '…'}`}</b>
    </h1>
    <span class="grow spacer"></span>
    <button class="btn p" type="button" aria-expanded={adding} onclick={() => (adding ? (adding = false) : openForm())}>{adding ? 'Close form' : 'New task'}</button>
  </div>

  {#if (shown && items.length) || channels.length > 1}
    <div class="toolbar">
      {#if shown && items.length && tabbed}
        {#if tabs.length > 7}
          <label class="pick"><span>project</span>
            <select class="select" aria-label="Project" value={tab} onchange={(e) => pick(e.currentTarget.value)}>
              {#each tabs as t (t.key)}<option value={t.key}>{t.label} · {t.open}</option>{/each}
            </select>
          </label>
        {:else}
          <Segmented
            compact
            label="Project"
            value={tab}
            options={tabs.map((t) => ({ value: t.key, label: t.label, count: t.open }))}
            onchange={pick}
          />
        {/if}
      {/if}
      {#if shown && items.length}
        <input
          class="input grow search"
          type="search"
          placeholder="Search tasks"
          aria-label="Search tasks"
          value={view.q}
          oninput={(e) => show({ ...view, project: tab, q: e.currentTarget.value }, true)}
        />
      {:else}
        <span class="grow"></span>
      {/if}
      {#if channels.length > 1}
        <label class="pick"><span aria-hidden="true">{ICON.node_tool}</span>
          <select class="select" aria-label="Channel" bind:value={channel} onchange={() => rememberChannel(channel)}>
            {#each channels as c (c)}<option value={c}>{c}</option>{/each}
          </select>
        </label>
      {/if}
    </div>
  {/if}

  {#if adding}
    <form class="card new" onsubmit={add}>
      <div class="chead"><b>New task</b><span class="scope">on {channel}</span></div>
      <label class="field">
        <span>Title</span>
        <input class="input" placeholder="What needs doing" bind:value={title} />
      </label>
      <label class="field">
        <span>Requirements</span>
        <textarea class="input grow" placeholder="What done looks like and what it must not touch" bind:value={body} use:autogrow={body}></textarea>
      </label>
      <div class="fgrid">
        <label class="field">
          <span>Priority</span>
          {#if levels.length}
            <select class="select" value={priority ?? String(defaultPriority)} onchange={(e) => (priority = e.currentTarget.value)}>
              {#each levels as l (l.value)}<option value={String(l.value)}>{l.name}</option>{/each}
            </select>
          {:else}
            <input class="input mono" value={priority ?? String(defaultPriority)} oninput={(e) => (priority = e.currentTarget.value)} inputmode="numeric" pattern="-?[0-9]*" />
          {/if}
        </label>
        {#if pickable.length}
          <label class="field">
            <span>Project</span>
            <select class="select" bind:value={newProject}>
              <option value="">No project</option>
              {#each pickable as p (p.id)}<option value={p.id}>{projectLabel(p, projects)}</option>{/each}
            </select>
          </label>
        {/if}
      </div>
      <div class="send">
        <button class="btn p" type="submit" disabled={busy || !title.trim()}>Add task</button>
        <small class="note">Dependencies are set on the task afterwards.</small>
      </div>
    </form>
  {/if}

  {#if error}
    <Banner tone="crit" detail={error}>Could not add work</Banner>
  {/if}

  <LoadGate {status} what="work" onretry={retry} retrying={channel ? work.pending : store.refetching}>
    <div class="lanes">
      {#if inSession.length}
        <section>
          <SectionHeader variant="pill" detail={inSession.length} hint="a session holds it">in session</SectionHeader>
          <div class="rows">
            {#each inSession as v (v.id)}<WorkRow item={v} {titles} {levels} project={label(v)} />{/each}
          </div>
        </section>
      {/if}

      <section>
        <SectionHeader variant="pill" detail={ready.length} hint="priority, then oldest">ready</SectionHeader>
        {#if ready.length === 0}
          {#if filtering && visible.length === 0}
            <Empty>Nothing here matches.{#snippet action()}<button class="lnk" type="button" onclick={() => show({ project: 'all', q: '' })}>Show every task</button>{/snippet}</Empty>
          {:else if view.q.trim() !== ''}
            <Empty>Nothing ready matches this search.{#snippet action()}<button class="lnk" type="button" onclick={() => show({ project: 'all', q: '' })}>Show every task</button>{/snippet}</Empty>
          {:else if items.length === closedCount}
            <Empty>No open work on {channel || 'this channel'}{closedCount ? '' : ' yet'}.{#snippet action()}<button class="lnk" type="button" onclick={openForm}>Add a task</button>{/snippet}</Empty>
          {:else if blocked.length}
            <Empty>Everything open is blocked.{#snippet action()}<button class="lnk" type="button" onclick={openForm}>Add a task</button>{/snippet}</Empty>
          {:else if inSession.length}
            <Empty>A session is on it.{#snippet action()}<button class="lnk" type="button" onclick={openForm}>Add a task</button>{/snippet}</Empty>
          {:else if published.length}
            <Empty>What is open is published and waits on its merge.{#snippet action()}<button class="lnk" type="button" onclick={openForm}>Add a task</button>{/snippet}</Empty>
          {:else}
            <Empty>Nothing open here.</Empty>
          {/if}
        {:else}
          <div class="rows">
            {#each ready as v (v.id)}<WorkRow item={v} {titles} {levels} project={label(v)} />{/each}
          </div>
        {/if}
      </section>

      {#if blocked.length}
        <section>
          <SectionHeader variant="pill" detail={blocked.length} hint="waits on another task">blocked</SectionHeader>
          <div class="rows">
            {#each blocked as v (v.id)}<WorkRow item={v} {titles} {levels} project={label(v)} />{/each}
          </div>
        </section>
      {/if}

      {#if published.length}
        <section>
          <SectionHeader variant="pill" detail={published.length} hint="its change waits on a merge or your acceptance">published</SectionHeader>
          <div class="rows">
            {#each published as v (v.id)}<WorkRow item={v} {titles} {levels} project={label(v)} />{/each}
          </div>
        </section>
      {/if}

      {#if closed.length}
        <section>
          <SectionHeader variant="pill" detail={closed.length}>
            closed
            {#snippet aside()}<button class="lnk" type="button" aria-expanded={showClosed} onclick={() => (showClosed = !showClosed)}>{showClosed ? 'hide' : 'show'}</button>{/snippet}
          </SectionHeader>
          {#if showClosed}
            <div class="rows">
              {#each closed as v (v.id)}<WorkRow item={v} {titles} {levels} project={label(v)} />{/each}
            </div>
          {/if}
        </section>
      {/if}
    </div>
  </LoadGate>
</div>

<style>
  .page {
    display: grid;
    gap: 14px;
    min-width: 0;
  }
  .lanes {
    display: grid;
    gap: 14px;
  }
  .lanes section {
    display: grid;
    gap: 4px;
  }
  .rows {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .new {
    max-width: 720px;
  }
  .send {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 14px;
  }
  .send small {
    font-size: 12px;
  }
  /* Adding a task is directing work, so the phone gets it too: 16px inputs
     so iOS does not zoom the form. */
  @media (max-width: 700px) {
    .spacer {
      display: none;
    }
    .search {
      flex-basis: 100%;
      order: -1;
    }
    .new :global(:is(input, select, textarea)) {
      font-size: 16px;
    }
    .send .btn {
      flex: 1;
    }
  }
</style>
