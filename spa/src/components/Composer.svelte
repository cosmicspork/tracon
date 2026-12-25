<script lang="ts">
  // A plain session is the default: its first message is queued after the
  // harness starts. Creating durable work items and plans is explicit.
  //
  // The prompt, then one bar of segments: each choice a start makes, left to
  // right in the order they depend on each other, each opening its own
  // popover. A value at its default is quiet; one the operator changed reads
  // in ink. What stops a start is said on the segment at fault and at the top
  // of the box (lib/composerBar.ts has the rules).
  import { Banner } from '@tracon/ui/svelte'
  import ReadinessBanner from './ReadinessBanner.svelte'
  import PreparationPreview from './PreparationPreview.svelte'
  import RepoPicker from './RepoPicker.svelte'
  import { api, ApiError } from '../lib/api'
  import { autogrow } from '../lib/autogrow'
  import { phaseDefaults } from '../lib/bindings'
  import { defaultChannel, rememberChannel, rememberedChannel } from '../lib/channel'
  import {
    BUDGET_CHIPS,
    CEILING_RESETS,
    SEGMENT_LABEL,
    bindingLine,
    branchText,
    budgetText,
    readIdentity,
    readsText,
    resolvedModel,
    runnerVisible,
    segmentAria,
    segmentFill,
    stepSegment,
    usageText,
    type Segment,
    type SegmentKey,
  } from '../lib/composerBar'
  import { digits, formatGrouped, formatTokens } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { filterModels, orderModels, recentModelValues } from '../lib/models'
  import { preparationBlock } from '../lib/preparation'
  import { cannotWork, headline, unready } from '../lib/readiness'
  import { eligibleNodes, harnessChoice, harnessTag, modelsForChannel, nodeHarnesses, nodeReadiness } from '../lib/nodes'
  import { defaultRepo, managedFor, projectRepo, repoLabel } from '../lib/repo'
  import { StartRequest } from '../lib/requestId'
  import { router } from '../lib/router.svelte'
  import { atOnce, defaultRuntime, limitsLine, nodeFit, nodeLimits, offeredRuntimes, runsOnLabel, runtimeChoiceText, runtimeVisible, shortOf, tierName } from '../lib/runtimes'
  import { store } from '../lib/store.svelte'
  import { startBlock, startLabel as startLabelFor } from '../lib/composerStart'
  import { defaultWhen, ruleOf, whenLabel, type WhenForm } from '../lib/schedules'
  import type { Prefill } from '../lib/prefill'
  import type { ManagedRepo, NodeInfo, PreparationPreview as Preparation, RepoNeeds, RepoReadiness, WorkView } from '../lib/types'

  let {
    item = null,
    phase = $bindable('execute'),
    preferredNodeId = null,
    preferredChannel = null,
    labels = false,
    prefill = null,
    ontargetchange = undefined,
  }: {
    item?: WorkView | null
    phase?: 'plan' | 'execute'
    preferredNodeId?: string | null
    preferredChannel?: string | null
    /** Show every segment's label at once (the first task, before any session). */
    labels?: boolean
    /** What the link that opened this page filled in. It starts nothing. */
    prefill?: Prefill | null
    ontargetchange?: (target: { nodeId: string | null; channel: string }) => void
  } = $props()

  // The page is keyed by the link, so another link is another composer.
  // svelte-ignore state_referenced_locally
  let prompt = $state(prefill?.prompt ?? '')
  const origin = $derived(prefill?.origin ?? undefined)
  let channel = $state('')
  let repo = $state('')
  let modelScope = $state<string | null>(null)
  let workspaceId = $state<string | null>(null)
  let repoScope = $state<string | null>(null)
  let branch = $state('')
  let base = $state('')
  let baseBranches = $state<{ default: string; branches: string[] } | null>(null)
  let model = $state('')
  let harness = $state('')
  let budget = $state('')
  let nodeId = $state<string | null>(null)
  // The runtime the start names (`execute_on`); empty lets the node's placement rules decide.
  let runtime = $state('')
  // When it starts: now, or kept as a schedule on the node that runs it.
  let when = $state<WhenForm>(defaultWhen())
  const scheduling = $derived(when.mode !== 'now')
  let busy = $state(false)
  let error = $state<string | null>(null)
  let savedItem = $state<string | null>(null)
  let structured = $state(false)
  // A coordinator: no repository or branch, and a second budget its sessions share.
  let coordinator = $state(false)
  let sessionsBudget = $state('')
  // The repositories it reads beside its own: null keeps its repository's
  // default, which is read for the repository chosen.
  let alsoRead = $state<string[] | null>(null)
  let alsoReadDefault = $state<string[]>([])
  let readTyped = $state('')
  let readError = $state<string | null>(null)
  const reads = $derived(alsoRead ?? alsoReadDefault)
  $effect(() => {
    const named = workspaceId ? '' : repo.trim()
    alsoRead = null
    alsoReadDefault = []
    if (!named) return
    let live = true
    api
      .alsoReadDefault(named)
      .then((d) => {
        if (live) alsoReadDefault = d.also_read
      })
      .catch(() => {})
    return () => {
      live = false
    }
  })
  function addRead() {
    const read = readIdentity(readTyped)
    if (typeof read !== 'string') {
      readError = read.error
      return
    }
    readError = null
    readTyped = ''
    if (!reads.includes(read)) alsoRead = [...reads, read]
  }
  /** The folder a read repository lands in: its name, without any `@ref`. */
  const readName = (read: string) => read.split('@')[0].replace(/\/+$/, '').split('/').at(-1)?.replace(/\.git$/, '') ?? read

  function dropRead(read: string) {
    alsoRead = reads.filter((r) => r !== read)
  }
  let modelQuery = $state('')
  // The phase an item was sent here to start: the mode segment's default.
  const initialPhase = phase
  // The channel first settled on: the channel segment's default.
  let initialChannel = $state<string | null>(null)
  $effect(() => {
    if (item) structured = true
  })

  // An archived channel takes no new sessions, so it is not offered.
  const channelNames = $derived(store.channels.filter((c) => !c.archived).map((c) => c.name))
  const channelInfo = $derived(store.channels.find((c) => c.name === channel))
  const memberships = $derived(Object.fromEntries(store.channels.map((c) => [c.name, c.nodes])))
  const eligible = $derived(
    eligibleNodes(store.nodes, memberships, channel).filter((node) => modelsForChannel(node, channel, store.providers, channelInfo?.bindings).length > 0),
  )
  const fallbackNode = $derived(eligible.find((node) => node.is_self) ?? eligible[0] ?? null)
  const selectedNode = $derived(eligible.find((node) => node.id === nodeId) ?? fallbackNode)
  // `node` keeps the operator's own row visible when no target is usable;
  // only `selectedNode` is ever sent to the API.
  const node = $derived(selectedNode ?? store.node)
  const atCeiling = $derived(channelInfo?.ceiling.state === 'at')
  const blocked = $derived(selectedNode === null)
  const offline = $derived(store.connectionLost)
  const sessionPhase = $derived<'plan' | 'execute' | 'coordinator'>(coordinator ? 'coordinator' : structured ? phase : 'execute')
  const bound = $derived(phaseDefaults(channelInfo?.bindings, sessionPhase))
  const models = $derived(selectedNode ? modelsForChannel(selectedNode, channel, store.providers, channelInfo?.bindings) : [])
  const recentModels = $derived(recentModelValues(store.sessions.values()))
  // Only a model either harness runs leaves a choice; otherwise its
  // credential decides, and the node says why if it is asked otherwise.
  const harnessOptions = $derived(harnessChoice(models.find((candidate) => candidate.value === model)))
  const defaultHarness = $derived(selectedNode ? nodeHarnesses(selectedNode).find((h) => h.default)?.id ?? null : null)
  // The one model the start runs for the phase it begins.
  const shownModel = $derived(resolvedModel({ chosen: model, bindings: channelInfo?.bindings, phase: sessionPhase, models }))
  const autoModel = $derived(resolvedModel({ chosen: '', bindings: channelInfo?.bindings, phase: sessionPhase, models }))
  const needsPlan = $derived(structured && phase === 'execute' && item !== null && !item.planned)
  // This node's own answers about a checkout here: readiness says whether a
  // session could work in it at all, preparation whether it could even be
  // prepared. Either refusing holds Start; the node would refuse it anyway.
  const local = $derived(selectedNode?.is_self === true && channel !== '' && repo.trim() !== '' && workspaceId === null)
  let readiness = $state<RepoReadiness | null>(null)
  let preparation = $state<Preparation | null>(null)
  let prepTimer: ReturnType<typeof setTimeout> | undefined
  $effect(() => {
    // A repository is named by its identity; what preparation reads is the
    // node's clone of it, when it has one yet.
    const named = repo.trim()
    const clone = managedRepos ? managedFor(named, managedRepos) : null
    const path = clone?.repo_path ?? (named.startsWith('/') ? named : '')
    clearTimeout(prepTimer)
    preparation = null
    if (!local || !path) return
    // Typed paths change a keystroke at a time; ask once they settle.
    prepTimer = setTimeout(async () => {
      try {
        const answer = await api.preparationPreview(path)
        if (answer.repo === path) preparation = answer
      } catch {
        preparation = null
      }
    }, 300)
    return () => clearTimeout(prepTimer)
  })
  const notWorkable = $derived(local ? cannotWork(readiness) : null)
  const prepBlocked = $derived(local ? preparationBlock(preparation) : null)
  const hasRepo = $derived(repo.trim() !== '' || workspaceId !== null)
  const ready = $derived(
    !blocked &&
      !atCeiling &&
      !offline &&
      !needsPlan &&
      notWorkable === null &&
      prepBlocked === null &&
      channel !== '' &&
      (hasRepo || coordinator) &&
      (item !== null || prompt.trim() !== '') &&
      (model === '' || models.some((candidate) => candidate.value === model)) &&
      !busy,
  )
  function nodeBlock(node: NodeInfo): string | null {
    const members = memberships[channel]
    if (members && !members.includes(node.id)) return `Not a member of ${channel}.`
    const readiness = nodeReadiness(node)
    if (!readiness.canRun) return readiness.detail
    if (modelsForChannel(node, channel, store.providers, channelInfo?.bindings).length === 0)
      return `No connected provider offers a model for ${channel}.`
    return null
  }
  function selectRepository(selection: { targetId: string; channel: string; repo: string; workspaceId: string | null }) {
    if (selectedNode?.id !== selection.targetId || channel !== selection.channel) return
    repo = selection.repo
    // An upload stays on this node; a peer is only ever sent a repository.
    workspaceId = selectedNode.is_self ? selection.workspaceId : null
    close()
  }

  $effect(() => {
    if (preferredChannel !== null) channel = preferredChannel
    if (preferredNodeId !== null) nodeId = preferredNodeId
  })
  $effect(() => {
    ontargetchange?.({ nodeId: selectedNode?.id ?? null, channel })
  })
  $effect(() => {
    const scope = selectedNode ? `${selectedNode.id}:${channel}:${sessionPhase}` : null
    if (scope === modelScope) return
    modelScope = scope
    model = ''
    budget = ''
  })
  $effect(() => {
    if (model && !models.some((candidate) => candidate.value === model)) model = ''
  })
  $effect(() => {
    if (harness && !harnessOptions.includes(harness)) harness = ''
  })
  // A workspace import belongs to the serving node and cannot be forwarded to
  // a peer. A choice is not carried into a different runner either: the
  // operator chooses again for the runner and channel they now mean.
  $effect(() => {
    const scope = selectedNode ? `${selectedNode.id}:${channel}` : null
    if (scope === repoScope) return
    repoScope = scope
    workspaceId = null
    repo = ''
  })

  // The channel the node actually has; the item's own channel when there is one.
  $effect(() => {
    if (item) {
      channel = item.channel
      return
    }
    if (!channel && channelNames.length) {
      channel = defaultChannel({
        names: channelNames,
        remembered: rememberedChannel(),
        nodeDefault: store.node?.default_channel,
        sessions: [...store.sessions.values()].filter((s) => s.node_id === store.node?.id),
      })
    }
  })
  $effect(() => {
    if (initialChannel === null && channel) initialChannel = channel
  })
  // The repository this channel worked in last is a local convenience only:
  // what this node has cloned says nothing about what a peer has.
  let managedRepos = $state<ManagedRepo[] | null>(null)
  $effect(() => {
    if (!node?.is_self || managedRepos !== null) return
    api
      .recentRepos()
      .then((d) => (managedRepos = d.managed))
      .catch(() => (managedRepos = []))
  })
  // An item's project names its repository, and a link can, on any runner: a peer is sent the
  // identity and clones it itself. Undefined while it is looked up, so the
  // channel's last repository does not get there first.
  let itemRepo = $state<string | null | undefined>(undefined)
  $effect(() => {
    const current = item
    if (!current?.project_id) {
      itemRepo = prefill?.repository ?? null
      return
    }
    itemRepo = undefined
    api
      .projects(current.channel)
      .then((d) => {
        if (item?.id === current.id) itemRepo = projectRepo(d.projects, current.project_id)
      })
      .catch(() => {
        if (item?.id === current.id) itemRepo = null
      })
  })
  $effect(() => {
    if (itemRepo && repo === '' && workspaceId === null) repo = itemRepo
  })
  $effect(() => {
    if (!node?.is_self || repo !== '' || workspaceId !== null || !channel || managedRepos === null || itemRepo !== null)
      return
    const last = defaultRepo(store.sessions.values(), node.id, channel, managedRepos)
    if (last) repo = last
  })
  // What the forge had when this node last fetched: a suggestion, never a
  // limit, so a branch pushed since can still be typed.
  $effect(() => {
    const named = repo.trim()
    baseBranches = null
    if (!node?.is_self || workspaceId !== null || named === '') return
    let live = true
    api
      .repoBranches(named)
      .then((d) => {
        if (live) baseBranches = d
      })
      .catch(() => {})
    return () => {
      live = false
    }
  })
  // What the repository's entry says its sessions need, so a runtime that
  // gives less is shown as refused before the click, as the node refuses it.
  let needs = $state<RepoNeeds | null>(null)
  const needsName = $derived(repoLabel(repo.trim()) || 'this repository')
  $effect(() => {
    const named = repo.trim()
    needs = null
    if (workspaceId !== null || named === '') return
    let live = true
    api
      .repoNeeds(named)
      .then((d) => {
        if (live) needs = d.memory_bytes || d.cpu ? d : null
      })
      .catch(() => {})
    return () => {
      live = false
    }
  })
  $effect(() => {
    if (bound.budget_tokens && !budget) budget = String(bound.budget_tokens)
  })

  // ---- the bar ----

  let openKey = $state<SegmentKey | null>(null)
  let root = $state<HTMLElement | null>(null)
  let textarea = $state<HTMLTextAreaElement | null>(null)
  const segEls: Partial<Record<SegmentKey, HTMLButtonElement>> = $state({})

  const usage = $derived(usageText(channelInfo?.ceiling))
  const modeValue = $derived(item ? phase : coordinator ? 'coordinator' : structured ? 'plan first' : 'session')
  const repoValue = $derived(
    workspaceId ? 'uploaded folder' : repo.trim() ? repoLabel(repo.trim()) : 'choose a repository',
  )
  // A gap the start can still go ahead with: the segment carries the warning.
  const repoGap = $derived(local && readiness !== null && notWorkable === null && unready(readiness).length > 0)
  const left = $derived.by<Segment[]>(() => {
    const out: Segment[] = [
      {
        key: 'channel',
        label: SEGMENT_LABEL.channel,
        icon: ICON.node_tool,
        value: channel || 'no channel',
        changed: initialChannel !== null && channel !== initialChannel,
        bad: atCeiling,
      },
    ]
    const nodeShown = runnerVisible({ eligible: eligible.length, selectedIsSelf: selectedNode ? selectedNode.is_self : null })
    if (nodeShown) {
      out.push({
        key: 'runner',
        label: SEGMENT_LABEL.runner,
        icon: ICON.harness,
        value: selectedNode?.name ?? 'no node',
        changed: selectedNode !== null && selectedNode.id !== fallbackNode?.id,
        bad: selectedNode === null,
      })
    }
    if (selectedNode && runtimeVisible(selectedNode, nodeShown)) {
      out.push({
        key: 'runtime',
        label: SEGMENT_LABEL.runtime,
        icon: ICON.runner,
        value: runtimeChoiceText(selectedNode, runtime),
        changed: runtime !== '',
      })
    }
    out.push(
      {
        key: 'model',
        label: SEGMENT_LABEL.model,
        icon: ICON.thought_or_model,
        value: shownModel.label ?? 'automatic',
        changed: shownModel.chosen,
        bad: selectedNode !== null && models.length === 0,
      },
      {
        key: 'mode',
        label: SEGMENT_LABEL.mode,
        icon: sessionPhase === 'plan' ? ICON.plan_update : ICON.execute,
        value: modeValue,
        changed: item ? phase !== initialPhase : structured || coordinator,
      },
    )
    // A coordinator works on no repository, so it has no repository or
    // branch to choose, and it starts now.
    if (coordinator) return out
    out.push(
      {
        key: 'repo',
        label: SEGMENT_LABEL.repo,
        icon: notWorkable || prepBlocked || repoGap ? ICON.warning : ICON.repo,
        value: repoValue,
        changed: hasRepo,
        want: !hasRepo,
        bad: notWorkable !== null || prepBlocked !== null,
      },
      {
        key: 'branch',
        label: SEGMENT_LABEL.branch,
        icon: ICON.branch,
        value: branchText(branch, base, baseBranches?.default ?? null),
        changed: branch.trim() !== '' || (base.trim() !== '' && base.trim() !== baseBranches?.default),
      },
    )
    // Other repositories it reads, read-only: shown once there is a default
    // or a choice, so a bar with neither does not grow a segment.
    if (hasRepo && !workspaceId && (reads.length > 0 || alsoRead !== null || openKey === 'reads' || alsoReadDefault.length > 0)) {
      out.push({
        key: 'reads',
        label: SEGMENT_LABEL.reads,
        icon: ICON.repo,
        value: readsText(reads),
        changed: alsoRead !== null,
      })
    }
    // A task already on the board starts now; a plain prompt can be kept
    // to start later or on a repeat.
    if (!item && !workspaceId) {
      out.push({
        key: 'when',
        label: SEGMENT_LABEL.when,
        icon: ICON.duration,
        value: whenLabel(when),
        changed: scheduling,
        bad: scheduling && typeof ruleOf(when) === 'string',
      })
    }
    return out
  })
  const right = $derived.by<Segment[]>(() => {
    const out: Segment[] = []
    if (usage) {
      out.push({ key: 'usage', label: SEGMENT_LABEL.usage, icon: ICON.usage, value: usage, changed: false, readonly: true, bad: atCeiling })
    }
    out.push({
      key: 'budget',
      label: SEGMENT_LABEL.budget,
      icon: ICON.budget_or_home,
      value: coordinator ? `${budgetText(budget)} · sessions ${sessionsBudget ? budgetText(sessionsBudget) : 'channel limit'}` : budgetText(budget),
      changed: budget !== (bound.budget_tokens ? String(bound.budget_tokens) : '') || sessionsBudget !== '',
    })
    return out
  })
  const order = $derived([...left, ...right].filter((s) => !s.readonly).map((s) => s.key))
  function toggle(key: SegmentKey) {
    if (offline) return
    openKey = openKey === key ? null : key
    modelQuery = ''
  }
  function close(refocus = false) {
    const was = openKey
    openKey = null
    if (refocus && was) segEls[was]?.focus()
  }
  // Under its own segment; the budget's is flipped to end at its right edge.
  let popStyle = $state('')
  $effect(() => {
    const key = openKey
    const el = key ? segEls[key] : null
    if (!key || !el || !root) {
      popStyle = ''
      return
    }
    const box = root.getBoundingClientRect()
    const seg = el.getBoundingClientRect()
    popStyle =
      key === 'budget'
        ? `right: ${Math.max(0, Math.round(box.right - seg.right))}px`
        : `left: ${Math.max(0, Math.min(Math.round(seg.left - box.left), Math.round(box.width - 340)))}px`
  })
  // A segment's and a popover's own clicks stop short of the window, so any
  // click that gets here is outside both.
  function onwindowclick() {
    if (openKey) close()
  }
  function onwindowkey(e: KeyboardEvent) {
    if (openKey && e.key === 'Escape') {
      e.preventDefault()
      close(true)
    }
  }
  function onsegkey(e: KeyboardEvent, key: SegmentKey) {
    if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
      e.preventDefault()
      segEls[stepSegment(order, key, e.key === 'ArrowRight' ? 1 : -1)]?.focus()
    } else if (e.key === 'ArrowUp' && e.altKey) {
      e.preventDefault()
      textarea?.focus()
    }
  }
  // The popover takes focus when a key opened it, so arrows and Enter work in it.
  function focusIn(node: HTMLElement) {
    if (document.activeElement && root?.contains(document.activeElement) && document.activeElement.classList.contains('seg')) {
      const first = node.querySelector<HTMLElement>('input, button.opt.sel, button.opt, button.pchip')
      first?.focus()
    }
  }

  function pickChannel(name: string) {
    if (item) return
    channel = name
    close()
  }
  function pickRunner(id: string) {
    // Each node offers its own runtimes: a choice made for another does not carry.
    if (id !== nodeId) runtime = ''
    nodeId = id
    close()
  }
  function pickRuntime(name: string) {
    runtime = name
    close()
  }
  function pickModel(value: string) {
    model = value
    close()
  }
  function pickMode(next: 'session' | 'plan' | 'execute' | 'coordinator') {
    if (item) phase = next === 'plan' ? 'plan' : 'execute'
    else {
      coordinator = next === 'coordinator'
      if (coordinator) when = defaultWhen()
      structured = next === 'plan'
      phase = structured ? 'plan' : 'execute'
    }
    close()
  }

  // Not reactive: only the next start reads it.
  const startRequest = new StartRequest()

  async function start(e: SubmitEvent) {
    e.preventDefault()
    if (!ready) return
    busy = true
    error = null
    savedItem = null
    openKey = null
    try {
      if (scheduling && !item) {
        const rule = ruleOf(when)
        if (typeof rule === 'string') throw new Error(rule)
        await api.createSchedule({
          channel,
          start: {
            prompt: prompt.trim(),
            repo_path: repo.trim(),
            ...(branch.trim() ? { branch: branch.trim() } : {}),
            ...(base.trim() ? { base: base.trim() } : {}),
            ...(model ? { model } : {}),
            ...(harness ? { harness } : {}),
            phase: structured ? 'plan' : 'execute',
            ...(budget === '' ? {} : { budget_tokens: Number(budget) }),
            ...(runtime ? { execute_on: runtime } : {}),
          },
          rule,
          overlap: when.overlap,
          ...(selectedNode && !selectedNode.is_self ? { node_id: selectedNode.id } : {}),
        })
        rememberChannel(channel)
        await store.refreshSchedules()
        router.go('/schedules')
        return
      }
      const common = {
        channel,
        repo_path: workspaceId ? '' : repo.trim(),
        workspace_id: workspaceId ?? undefined,
        branch: branch.trim() || undefined,
        base: base.trim() || undefined,
        phase: sessionPhase,
        model: model || undefined,
        budget_tokens: budget === '' ? undefined : Number(budget),
        node_id: selectedNode && !selectedNode.is_self ? selectedNode.id : undefined,
        execute_on: runtime || undefined,
        harness: harness || undefined,
        origin,
      }
      if (coordinator) {
        const session = await api.createSession({
          channel,
          phase: 'coordinator',
          model: model || undefined,
          budget_tokens: budget === '' ? undefined : Number(budget),
          sessions_budget_tokens: sessionsBudget === '' ? undefined : Number(sessionsBudget),
          node_id: selectedNode && !selectedNode.is_self ? selectedNode.id : undefined,
          execute_on: runtime || undefined,
          harness: harness || undefined,
          origin,
          initial_prompt: prompt.trim(),
          request_id: startRequest.idFor({ channel, phase: 'coordinator', initial_prompt: prompt.trim() }),
        })
        startRequest.settle(null)
        rememberChannel(channel)
        await store.refetch()
        router.go(`/sessions/${session.id}`)
        return
      }
      const lines = prompt.trim().split('\n')
      // Named only when changed here: otherwise the node takes its repository's default.
      const readsField = alsoRead === null ? {} : { also_read: alsoRead }
      // A start the node could not answer for keeps its request id, so
      // pressing start again finds the session if it was made.
      const create = (spec: Parameters<typeof api.createSession>[0]) =>
        api.createSession({ ...spec, request_id: startRequest.idFor(spec) })
      const session = item
        ? await create({ ...common, ...readsField, work_item_id: item.id })
        : structured
          ? (await api.compose({ ...common, phase: 'plan', title: lines[0], body: lines.slice(1).join('\n').trim() })).session
          : await create({ ...common, ...readsField, initial_prompt: prompt.trim() })
      startRequest.settle(null)
      if (!item) rememberChannel(channel)
      await store.refetch()
      router.go(`/sessions/${session.id}`)
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
      startRequest.settle(e instanceof ApiError ? e.kind : null)
      if (e instanceof ApiError && e.workItemId) savedItem = e.workItemId
    } finally {
      busy = false
    }
  }

  function onkeydown(e: KeyboardEvent) {
    // Enter sends; a newline needs a modifier, as it does everywhere else a
    // message is typed. Alt+↓ goes to the bar.
    if (e.key === 'ArrowDown' && e.altKey) {
      e.preventDefault()
      segEls[order[0]]?.focus()
      return
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.altKey) {
      e.preventDefault()
      ;(e.currentTarget as HTMLElement).closest('form')?.requestSubmit()
    }
  }

  // The button always names its action; a reason it can't be pressed is
  // shown where the problem is, and describes the button (#1578).
  const startLabel = $derived(startLabelFor({ busy, scheduling, item: !!item, coordinator, phase, structured }))
  const block = $derived(busy ? null : startBlock({ offline, atCeiling, hasRepo, coordinator, notWorkable, prepBlocked }))
  const uid = $props.id()
  const segId = (key: string) => `${uid}-seg-${key}`
  const blockedBy = $derived(
    !block
      ? undefined
      : block.on === 'offline'
        ? `${uid}-offline`
        : block.on === 'prepare'
          ? `${uid}-prepare`
          : block.on === 'repo'
            ? segId('repo')
            : right.some((s) => s.key === 'usage')
              ? segId('usage')
              : segId('channel'),
  )
  const plainStart = $derived(!busy && !offline && !atCeiling && (hasRepo || coordinator) && !notWorkable && !prepBlocked && !item)
  const modelRows = $derived.by(() => {
    const { recent, rest } = orderModels(filterModels(models, modelQuery), recentModels)
    return [...recent.map((m) => ({ ...m, recent: true })), ...rest.map((m) => ({ ...m, recent: false }))]
  })
  // The default and a few more; any other base is typed.
  const BASE_CHIPS = 8
  const shownChips = $derived.by(() => {
    if (!baseBranches) return []
    const rest = baseBranches.branches.filter((b) => b !== baseBranches!.default)
    return [baseBranches.default, ...rest].slice(0, BASE_CHIPS)
  })
</script>

<svelte:window onclick={onwindowclick} onkeydown={onwindowkey} />

<form class="cmp" class:offline class:labels onsubmit={start} bind:this={root}>
  <div class="cbox">
    {#if atCeiling && channelInfo?.ceiling.ceiling}
      <Banner tone="crit" icon={ICON.failed} class="cbanner" data-testid="ceiling"
        >{channel} is at its daily ceiling ({formatTokens(channelInfo.ceiling.ceiling)} tokens); new sessions are refused until {CEILING_RESETS}.
        {#if !item && channelNames.length > 1}<button type="button" class="lnk" onclick={(e) => { e.stopPropagation(); toggle('channel') }}>Use another channel</button>{/if}</Banner
      >
    {:else if local}
      <!-- Readiness is this node's answer about its own clone; a peer's is not
           readable from here. -->
      <ReadinessBanner {channel} {repo} workItem={item?.id ?? null} bind:view={readiness} inbox />
    {/if}
    {#if prepBlocked}
      <div id="{uid}-prepare" class="cbanner-wrap"><Banner tone="crit" icon={ICON.failed} class="cbanner"
        >{prepBlocked} · <button type="button" class="lnk" onclick={(e) => { e.stopPropagation(); toggle('repo') }}>show why</button></Banner
      ></div>
    {/if}
    {#if needsPlan}
      <Banner tone="crit" icon={ICON.failed} class="cbanner">This task has no plan yet: run a plan session first.</Banner>
    {/if}

    {#if item}
      <div class="on-item">
        <span class="lbl">{phase === 'plan' ? 'Plan' : 'Execute'}</span>
        <span class="ttl">{item.title}</span>
        <a href="/tasks/{item.id}">open task</a>
      </div>
    {:else}
      {#if prefill}
        <Banner tone="info" icon={ICON.fetch} class="cbanner" data-testid="prefilled"
          >Filled in by a link{#if prefill.origin}{' '}from <a class="lnk" href={prefill.origin} target="_blank" rel="noopener noreferrer">{new URL(prefill.origin).host}</a>{/if}. Read it before you start it.
          <button type="button" class="lnk" onclick={() => router.go('/')}>Clear</button></Banner
        >
      {/if}
      <textarea
        class="cta grow"
        bind:this={textarea}
        bind:value={prompt}
        use:autogrow={prompt}
        {onkeydown}
        rows="2"
        placeholder={structured ? 'What should this plan cover?' : 'What should get done?'}
        aria-label={structured ? 'What should this plan cover?' : 'What should get done?'}
        spellcheck="false"
        disabled={busy || offline}
      ></textarea>
    {/if}

    <div class="bar">
      <div class="segrow" role="toolbar" aria-label="Start options">
        <div class="segs">
          {#each left as s, i (s.key)}
            {@const bg = segmentFill({ index: i, open: openKey === s.key, bad: !!s.bad && (s.key === 'channel' || s.key === 'runner'), lead: i === 0 })}
            {@const next = i + 1 < left.length ? segmentFill({ index: i + 1, open: openKey === left[i + 1].key, bad: !!left[i + 1].bad && (left[i + 1].key === 'channel' || left[i + 1].key === 'runner'), lead: false }) : 'transparent'}
            <button
              type="button"
              class="seg"
              class:first={i === 0}
              class:lead={i === 0 && openKey !== s.key && !s.bad}
              class:set={s.changed}
              class:on={openKey === s.key}
              class:bad={!!s.bad}
              class:want={!!s.want && openKey !== s.key}
              style="background: {bg}"
              id={segId(s.key)}
              bind:this={segEls[s.key]}
              onclick={(e) => {
                e.stopPropagation()
                toggle(s.key)
              }}
              onkeydown={(e) => onsegkey(e, s.key)}
              aria-label={segmentAria(s)}
              aria-haspopup="dialog"
              aria-expanded={openKey === s.key}
              disabled={offline}
              data-seg={s.key}
            >
              <span class="tag" aria-hidden="true">{s.label}</span>
              <span class="ic" aria-hidden="true">{s.icon}</span>
              <span class="val">{s.value}</span>
            </button>
            <span class="pl" style="background: {next}" aria-hidden="true"><i style="background: {bg}"></i></span>
          {/each}
        </div>
        <div class="segs right">
          {#each right as s, i (s.key)}
            {@const bg = segmentFill({ index: i, open: openKey === s.key, bad: !!s.bad, lead: false })}
            {@const prev = i > 0 ? segmentFill({ index: i - 1, open: openKey === right[i - 1].key, bad: !!right[i - 1].bad, lead: false }) : 'transparent'}
            <span class="pl r" class:static={s.readonly} style="background: {prev}" aria-hidden="true"><i style="background: {bg}"></i></span>
            {#if s.readonly}
              <span
                class="seg static"
                class:bad={!!s.bad}
                class:last={i === right.length - 1}
                style="background: {bg}"
                role="note"
                id={segId(s.key)}
                aria-label={segmentAria(s)}
                title="Today's usage on {channel} against its ceiling"
                data-seg={s.key}
              >
                <span class="tag" aria-hidden="true">{s.label}</span>
                <span class="ic" aria-hidden="true">{s.icon}</span>
                <span class="val">{s.value}</span>
              </span>
            {:else}
              <button
                type="button"
                class="seg"
                class:last={i === right.length - 1}
                class:set={s.changed}
                class:on={openKey === s.key}
                style="background: {bg}"
                id={segId(s.key)}
                bind:this={segEls[s.key]}
                onclick={(e) => {
                  e.stopPropagation()
                  toggle(s.key)
                }}
                onkeydown={(e) => onsegkey(e, s.key)}
                aria-label={segmentAria(s)}
                aria-haspopup="dialog"
                aria-expanded={openKey === s.key}
                disabled={offline}
                data-seg={s.key}
              >
                <span class="tag" aria-hidden="true">{s.label}</span>
                <span class="ic" aria-hidden="true">{s.icon}</span>
                <span class="val">{s.value}</span>
              </button>
            {/if}
          {/each}
        </div>
      </div>
      {#if block?.on === 'offline'}<span id="{uid}-offline" class="vh">Offline</span>{/if}
      <button class="go" type="submit" disabled={!ready} aria-label={startLabel} aria-describedby={blockedBy} title={block?.text}>
        <span class="gl">{startLabel}</span>
        {#if plainStart}<span class="k" aria-hidden="true">↵</span>{/if}
        <span class="gs" aria-hidden="true">{sessionPhase === 'plan' ? ICON.plan_update : ICON.submitted}</span>
      </button>
    </div>
  </div>

  {#if openKey}
    <div class="pops">
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <div
        class="pop popover"
        class:wide={openKey === 'repo'}
        style={popStyle}
        role="dialog"
        tabindex="-1"
        aria-label={SEGMENT_LABEL[openKey]}
        onclick={(e) => e.stopPropagation()}
        use:focusIn
        data-pop={openKey}
      >
        {#if openKey === 'channel'}
          <div class="hd">Channel</div>
          {#if item}
            <p class="note">This task belongs to {item.channel}; it starts there.</p>
          {/if}
          {#each channelNames as name (name)}
            {@const info = store.channels.find((c) => c.name === name)}
            {@const full = info?.ceiling.state === 'at'}
            <button type="button" class="opt" class:sel={name === channel} disabled={item !== null && name !== channel} onclick={() => pickChannel(name)}>
              <span class="tick">{name === channel ? ICON.check_mark : ''}</span>
              <span
                ><span class="nm">{name}</span>{#if full}<span class="sub crit">at its ceiling: refused until {CEILING_RESETS}</span>{:else if !info?.ceiling.ceiling}<span class="sub">no daily ceiling</span>{/if}</span
              >
              <span class="mt">{info?.ceiling.ceiling ? `${formatTokens(info.ceiling.usage_today)} / ${formatTokens(info.ceiling.ceiling)}` : info ? formatTokens(info.ceiling.usage_today) : ''}</span>
            </button>
          {/each}
          <div class="ft">Remembered from your last start on this node.</div>
        {:else if openKey === 'runner'}
          <div class="hd">Which node supervises it</div>
          {#each store.nodes as n (n.id)}
            {@const reason = nodeBlock(n)}
            {@const fit = nodeFit(n, needs, needsName)}
            <button type="button" class="opt" class:sel={selectedNode?.id === n.id} class:no={reason !== null} disabled={reason !== null} onclick={() => pickRunner(n.id)}>
              <span class="tick">{selectedNode?.id === n.id ? ICON.check_mark : ''}</span>
              <span
                ><span class="nm">{n.name}</span><span class="sub" class:crit={reason !== null || fit.blocked !== null} class:wait={fit.redirect !== null}
                  >{reason ??
                    (fit.redirect
                      ? `${fit.why}, so this session would use ${runsOnLabel(fit.redirect.runtime, n.is_self)}`
                      : (fit.blocked ?? `${n.is_self ? 'this node' : 'peer'} · ready · ${nodeHarnesses(n).map((h) => h.id).join(', ')}`))}</span
                ><span class="sub lim">{nodeLimits(n)}</span></span
              >
              <span class="mt">{offeredRuntimes(n).length ? runtimeChoiceText(n, '') : n.is_self ? 'this node' : 'peer'}</span>
            </button>
          {/each}
          <div class="ft">Changing the node clears the repository: each node has its own clones.</div>
        {:else if openKey === 'runtime' && selectedNode}
          {@const fallback = defaultRuntime(selectedNode)}
          {@const fit = nodeFit(selectedNode, needs, needsName)}
          <div class="hd">Where {selectedNode.name} runs this session</div>
          <p class="note">{selectedNode.name} supervises it: it holds the session, brokers its credentials and gates its calls. This chooses the sandbox the agent works in.</p>
          <button type="button" class="opt" class:sel={runtime === ''} class:no={fit.blocked !== null} disabled={fit.blocked !== null} onclick={() => pickRuntime('')}>
            <span class="tick">{runtime === '' ? ICON.check_mark : ''}</span>
            <span
              ><span class="nm">Let {selectedNode.name} decide</span><span class="sub" class:wait={fit.redirect !== null} class:crit={fit.blocked !== null}
                >{fit.redirect
                  ? `${fit.why}, so it would use ${runsOnLabel(fit.redirect.runtime, selectedNode.is_self)}`
                  : (fit.blocked ??
                    (fallback ? `today that is ${runsOnLabel(fallback.runtime, selectedNode.is_self)}, by its placement rules` : 'by its placement rules'))}</span
              ></span
            >
            <span class="mt"></span>
          </button>
          {#each offeredRuntimes(selectedNode) as r (r.runtime)}
            {@const short = shortOf(r, needs, selectedNode.name, needsName)}
            {@const down = r.ready === false ? (r.not_ready ?? 'not ready') : null}
            <button type="button" class="opt" class:sel={runtime === r.runtime} class:no={short !== null} disabled={short !== null} onclick={() => pickRuntime(r.runtime)}>
              <span class="tick">{runtime === r.runtime ? ICON.check_mark : ''}</span>
              <span
                ><span class="nm">{runsOnLabel(r.runtime, selectedNode.is_self)}</span><span class="sub" class:crit={short !== null} class:wait={short === null && down !== null}
                  >{short ??
                    [tierName(r.tier), `on ${selectedNode.name} itself`, down ? `not ready: ${down}` : null]
                      .filter(Boolean)
                      .join(' · ')}</span
                ><span class="sub lim">{[limitsLine(r), atOnce(r)].filter(Boolean).join(' · ')}</span></span
              >
              <span class="mt">{r.default ? 'default now' : ''}</span>
            </button>
          {/each}
          <div class="ft">A runtime {selectedNode.name} cannot use for this session refuses the start and says why; it never falls back to another.</div>
        {:else if openKey === 'model'}
          <div class="hd">Model</div>
          {#if models.length > 8}
            <label class="pin">
              <span class="ic" aria-hidden="true">{ICON.search}</span>
              <input bind:value={modelQuery} placeholder="Search models" aria-label="Search models" spellcheck="false" />
            </label>
          {/if}
          {#if models.length === 0}
            <p class="note crit">No model for this channel · declare one on a provider</p>
          {:else}
            {#if modelQuery.trim() === ''}
              <button type="button" class="opt" class:sel={model === ''} onclick={() => pickModel('')}>
                <span class="tick">{model === '' ? ICON.check_mark : ''}</span>
                <span><span class="nm">automatic</span><span class="sub">{bindingLine(channel, channelInfo?.bindings, models)}</span></span>
                <span class="mt">→ {autoModel.label ?? 'node default'}</span>
              </button>
            {/if}
            {#each modelRows as m (m.value)}
              {@const tag = harnessTag(m)}
              <button type="button" class="opt" class:sel={model === m.value} onclick={() => pickModel(m.value)}>
                <span class="tick">{model === m.value ? ICON.check_mark : ''}</span>
                <span><span class="nm">{m.name}</span>{#if m.name.toLowerCase() !== m.value.toLowerCase()}<span class="sub">{m.value}</span>{/if}</span>
                <span class="mt">{[m.recent ? 'recent' : '', tag ?? ''].filter(Boolean).join(' · ')}</span>
              </button>
            {/each}
          {/if}
          <div class="ft">
            <span class="dim full">Resets to the channel default on each start.</span>
            {#if harnessOptions.length > 1}
              <span>Harness</span>
              <button type="button" class="chip solid pchip" class:sel={harness === ''} onclick={() => (harness = '')}
                >auto{defaultHarness ? ` · ${defaultHarness}` : ''}</button
              >
              {#each harnessOptions as option (option)}
                <button type="button" class="chip solid pchip" class:sel={harness === option} onclick={() => (harness = option)}>{option}</button>
              {/each}
            {/if}
          </div>
        {:else if openKey === 'mode'}
          <div class="hd">Mode</div>
          {#if item}
            <button type="button" class="opt" class:sel={phase === 'plan'} onclick={() => pickMode('plan')}>
              <span class="tick">{phase === 'plan' ? ICON.check_mark : ''}</span>
              <span><span class="nm">plan</span><span class="sub">Writes the plan.</span></span>
              <span class="mt"></span>
            </button>
            <button type="button" class="opt" class:sel={phase === 'execute'} onclick={() => pickMode('execute')}>
              <span class="tick">{phase === 'execute' ? ICON.check_mark : ''}</span>
              <span><span class="nm">execute</span><span class="sub">Follows the plan, then submits for review.</span></span>
              <span class="mt"></span>
            </button>
            {#if needsPlan}<p class="note crit">This task has no plan yet: run a plan session first.</p>{/if}
          {:else}
            <button type="button" class="opt" class:sel={!structured && !coordinator} onclick={() => pickMode('session')}>
              <span class="tick">{!structured && !coordinator ? ICON.check_mark : ''}</span>
              <span><span class="nm">session</span><span class="sub">Start on it now. No task or plan.</span></span>
              <span class="mt"></span>
            </button>
            <button type="button" class="opt" class:sel={structured} onclick={() => pickMode('plan')}>
              <span class="tick">{structured ? ICON.check_mark : ''}</span>
              <span><span class="nm">plan first</span><span class="sub">Creates a task, then plans it.</span></span>
              <span class="mt"></span>
            </button>
            <button type="button" class="opt" class:sel={coordinator} onclick={() => pickMode('coordinator')}>
              <span class="tick">{coordinator ? ICON.check_mark : ''}</span>
              <span
                ><span class="nm">coordinator</span><span class="sub"
                  >Starts and directs sessions for you. No repository; a scratch folder with no network.</span
                ></span
              >
              <span class="mt"></span>
            </button>
          {/if}
        {:else if openKey === 'repo'}
          {#if selectedNode}
            <RepoPicker
              bind:value={repo}
              bind:workspaceId
              {channel}
              targetId={selectedNode.id}
              peer={selectedNode.is_self ? null : selectedNode.name}
              nodeName={selectedNode.name}
              onselect={selectRepository}
            />
            {#if (repo && !workspaceId && preparation) || (local && readiness)}
              <div class="ready-in">
                {#if local && readiness && headline(readiness)}<p class="note">{headline(readiness)}</p>{/if}
                {#if repo && !workspaceId}<PreparationPreview view={preparation} />{/if}
              </div>
            {/if}
          {:else}
            <p class="note crit">Choose a usable runner before selecting a repository.</p>
          {/if}
        {:else if openKey === 'reads'}
          <div class="hd">Also reads</div>
          {#each reads as read (read)}
            <div class="opt sel">
              <span class="tick">{ICON.repo}</span>
              <span><span class="nm">{readName(read)}</span><span class="sub">{read} · read-only at /repos/{readName(read)}</span></span>
              <button type="button" class="lnk" aria-label="Stop reading {read}" onclick={() => dropRead(read)}>×</button>
            </div>
          {:else}
            <p class="note">Only its own repository.</p>
          {/each}
          <div class="fld">
            <div class="pin">
              <input
                bind:value={readTyped}
                placeholder="github.com/owner/name"
                aria-label="Another repository to read"
                spellcheck="false"
                onkeydown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault()
                    addRead()
                  }
                }}
              />
              <button type="button" class="chip solid pchip" onclick={addRead}>Add</button>
            </div>
            {#if readError}<p class="note crit">{readError}</p>{/if}
          </div>
          <div class="ft">
            Each is copied at its default branch and mounted read-only; only its own repository gets a branch, checks and a
            review. The channel needs a forge credential that can clone each one.
            {#if alsoRead !== null}<button type="button" class="lnk" onclick={() => (alsoRead = null)}>Use the repository’s default</button>{/if}
          </div>
        {:else if openKey === 'branch'}
          <div class="fld">
            <label for="composer-branch">Branch</label>
            <div class="pin">
              <span class="ic" aria-hidden="true">{ICON.branch}</span>
              <input id="composer-branch" bind:value={branch} placeholder="named by the agent" spellcheck="false" />
            </div>
          </div>
          <div class="fld">
            <label for="composer-base">From</label>
            {#if shownChips.length}
              <div class="chips">
                {#each shownChips as name (name)}
                  {@const isDefault = name === baseBranches?.default}
                  <button
                    type="button"
                    class="chip solid pchip"
                    class:sel={base.trim() === name || (isDefault && base.trim() === '')}
                    onclick={() => (base = isDefault ? '' : name)}>{name}{isDefault ? ' · default' : ''}</button
                  >
                {/each}
              </div>
            {/if}
            <div class="pin">
              <input
                id="composer-base"
                bind:value={base}
                placeholder={baseBranches ? `${baseBranches.default}  (default)` : 'default branch'}
                spellcheck="false"
              />
            </div>
          </div>
          <div class="ft">A branch the forge already has is continued as it is.</div>
        {:else if openKey === 'when'}
          <div class="hd">When it starts</div>
          <div class="segmented when-mode" role="radiogroup" aria-label="When it starts">
            {#each [['now', 'Now'], ['once', 'Once, later'], ['repeat', 'On a repeat']] as [m, label] (m)}
              <button
                type="button"
                role="radio"
                aria-checked={when.mode === m}
                class:on={when.mode === m}
                onclick={() => (when.mode = m as WhenForm['mode'])}>{label}</button
              >
            {/each}
          </div>
          {#if when.mode === 'once'}
            <label class="wf"><span>At</span><input type="datetime-local" bind:value={when.once} /></label>
          {:else if when.mode === 'repeat'}
            <div class="wgrid">
              <label class="wf"
                ><span>Every</span><select bind:value={when.unit}
                  ><option value="day">day</option><option value="weekday">weekday</option><option value="week"
                    >week</option
                  ><option value="hour">hour</option></select
                ></label
              >
              {#if when.unit === 'week'}
                <label class="wf"
                  ><span>On</span><select bind:value={when.on}>
                    {#each ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'] as d (d)}<option value={d}>{d}</option>{/each}
                  </select></label
                >
              {/if}
              <label class="wf"
                ><span>{when.unit === 'hour' ? 'Minute past' : 'At'}</span><input
                  bind:value={when.at}
                  spellcheck="false"
                /></label
              >
              <label class="wf"><span>Time zone</span><input bind:value={when.tz} spellcheck="false" /></label>
            </div>
          {/if}
          {#if when.mode !== 'now'}
            <label class="wf"
              ><span>If the last run is still going</span><select bind:value={when.overlap}
                ><option value="skip">skip this one</option><option value="start">start anyway</option></select
              ></label
            >
            {#if typeof ruleOf(when) === 'string'}<p class="note crit">{ruleOf(when)}</p>{/if}
            <div class="ft">
              The schedule is kept on {selectedNode?.name ?? 'the node'}, the node that will run it, whether or not this
              browser is open. Each run is a new session on a new branch.
            </div>
          {/if}
        {:else if openKey === 'budget'}
          <div class="hd">Token budget</div>
          <div class="chips">
            {#each BUDGET_CHIPS as c (c.label)}
              <button type="button" class="chip solid pchip" class:sel={budget === c.value} onclick={() => (budget = c.value)}>{c.label}</button>
            {/each}
          </div>
          <div class="fld">
            <div class="pin">
              <input
                value={budget ? formatGrouped(Number(budget)) : ''}
                placeholder="custom, e.g. 750,000"
                inputmode="numeric"
                aria-label="Custom budget"
                spellcheck="false"
                oninput={(e) => {
                  const raw = (e.currentTarget as HTMLInputElement).value
                  budget = raw.replace(/\D/g, '') ? String(digits(raw)) : ''
                }}
              />
              <span class="dim">tokens</span>
            </div>
          </div>
          {#if coordinator}
            <div class="fld">
              <label for="composer-sessions-budget">Its sessions, between them</label>
              <div class="pin">
                <input
                  id="composer-sessions-budget"
                  value={sessionsBudget ? formatGrouped(Number(sessionsBudget)) : ''}
                  placeholder="the channel's agent limit"
                  inputmode="numeric"
                  spellcheck="false"
                  oninput={(e) => {
                    const raw = (e.currentTarget as HTMLInputElement).value
                    sessionsBudget = raw.replace(/\D/g, '') ? String(digits(raw)) : ''
                  }}
                />
                <span class="dim">tokens</span>
              </div>
            </div>
          {/if}
          <div class="ft">
            Counts input, output and cached-read tokens. The session stops at the cap.{coordinator
              ? ' The first is the coordinator’s own; the second is what the sessions it starts may spend together, and a start that could pass it is refused.'
              : ''} Resets to the channel default on each start.
          </div>
        {/if}
      </div>
    </div>
  {/if}

  {#if error}
    <Banner tone="crit" role="alert" class="cerr"
      >could not start <b>· {error}</b>
      {#if savedItem}<i>What you typed is saved as a task · <a href="/tasks/{savedItem}">open it</a></i>{/if}</Banner
    >
  {/if}
</form>

<style>
  .cbanner-wrap {
    display: contents;
  }
  .vh {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  .cmp {
    position: relative;
    min-width: 0;
  }
  .cbox {
    background: var(--s1);
    border-radius: 10px;
    box-shadow: inset 0 0 0 1px var(--rule);
    min-width: 0;
  }
  /* The box's own lines are @tracon/ui's banner with an icon, flat on the
     box's surface and rounded to its top. */
  .cbox > :global(.banner.cbanner) {
    grid-template-columns: 18px minmax(0, 1fr);
    gap: 8px;
    padding: 9px 14px;
    font: 12.5px/1.5 var(--sans);
    border-radius: 10px 10px 0 0;
    background: var(--wash-crit);
  }
  /* News rather than a refusal: a link filled the form in. */
  .cbox > :global(.banner.info.cbanner) {
    background: color-mix(in srgb, var(--acc) 12%, transparent);
  }
  .cbox > :global(.banner.info.cbanner a.lnk) {
    margin-left: 0;
  }
  .cbox > :global(.banner.cbanner + .banner.cbanner) {
    border-radius: 0;
  }
  .cbox > :global(.banner.cbanner > .gi) {
    font-size: inherit;
  }
  .cbox > :global(.banner.cbanner .lnk) {
    font-size: 12px;
    margin-left: 6px;
  }
  .cta {
    display: block;
    width: 100%;
    box-sizing: border-box;
    min-height: 76px;
    resize: none;
    border: 0;
    outline: 0;
    background: transparent;
    color: var(--ink);
    font: 15px/1.5 var(--sans);
    padding: 14px 16px 6px;
  }
  .cta:focus-visible {
    outline: none;
  }
  .cta::placeholder {
    color: var(--dim);
  }
  .on-item {
    display: flex;
    gap: 10px;
    align-items: baseline;
    padding: 14px 16px 8px;
    min-width: 0;
  }
  .on-item .lbl {
    font: 500 12px var(--sans);
    color: var(--dim);
  }
  .on-item .ttl {
    font: 15px var(--sans);
    color: var(--ink);
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .on-item a {
    font: 12.5px var(--sans);
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px 10px 12px;
    min-width: 0;
  }
  /* When the bar is wider than the box, the right-hand group (usage and
     budget) goes to a line of its own rather than cutting values short. */
  .segrow {
    display: flex;
    flex: 1;
    flex-wrap: wrap;
    min-width: 0;
    gap: 8px 10px;
  }
  .labels .segrow {
    row-gap: 24px;
  }
  .segs {
    display: flex;
    align-items: stretch;
    height: 26px;
    font: 12px var(--mono);
    min-width: 0;
  }
  .segs.right {
    margin-left: auto;
    flex: none;
  }
  .seg {
    position: relative;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 10px;
    height: 26px;
    white-space: nowrap;
    border: 0;
    border-radius: 0;
    font: 12px var(--mono);
    color: var(--ink2);
    cursor: pointer;
    transition: filter 0.12s;
    min-width: 0;
  }
  .seg .val {
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 28ch;
  }
  .seg.set,
  .seg.on {
    color: var(--ink);
  }
  .seg.lead {
    color: var(--acc-ink);
  }
  .seg.want {
    color: var(--acc);
  }
  .seg.bad {
    color: var(--crit);
  }
  .seg:hover,
  .seg:focus-visible {
    filter: brightness(1.18);
  }
  .seg:focus-visible {
    outline: none;
    box-shadow: inset 0 0 0 2px var(--ink);
  }
  .seg:disabled {
    cursor: default;
  }
  .seg.first {
    border-radius: 13px 0 0 13px;
    padding-left: 12px;
  }
  .seg.last {
    border-radius: 0 13px 13px 0;
    padding-right: 12px;
  }
  .seg.static {
    cursor: default;
  }
  .seg.static:hover {
    filter: none;
  }
  /* The arrow between two segments: the left one's fill as a triangle on
     the right one's. Drawn, not a glyph. */
  .pl {
    width: 10px;
    height: 26px;
    flex: none;
    position: relative;
  }
  .pl > i {
    position: absolute;
    inset: 0;
    clip-path: polygon(0 0, 100% 50%, 0 100%);
  }
  .pl.r > i {
    clip-path: polygon(100% 0, 0 50%, 100% 100%);
  }
  .tag {
    position: absolute;
    left: 8px;
    bottom: calc(100% + 5px);
    font: 10px var(--mono);
    letter-spacing: 0.04em;
    color: var(--dim);
    background: var(--s1);
    padding: 0 4px;
    border-radius: 3px;
    opacity: 0;
    transform: translateY(2px);
    transition:
      opacity 0.12s,
      transform 0.12s;
    pointer-events: none;
    white-space: nowrap;
  }
  .seg:hover .tag,
  .seg:focus-visible .tag,
  .labels .tag {
    opacity: 1;
    transform: none;
  }
  .labels .bar {
    padding-top: 22px;
  }
  .go {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 30px;
    padding: 0 14px 0 12px;
    border-radius: 15px;
    border: 0;
    background: var(--acc);
    color: var(--acc-ink);
    font: 600 13px var(--sans);
    flex: none;
    cursor: pointer;
  }
  .go .k {
    font: 11px var(--mono);
    opacity: 0.7;
  }
  .go .gs {
    display: none;
    font: 17px var(--mono);
  }
  .go:disabled {
    background: var(--s3);
    color: var(--dim);
    cursor: default;
  }
  .offline .cta,
  .offline .segrow {
    opacity: 0.45;
    pointer-events: none;
  }

  /* popovers */
  .pops {
    position: relative;
    height: 0;
    z-index: 5;
  }
  .pop {
    position: absolute;
    top: -4px;
    width: 340px;
    max-width: 100%;
    max-height: min(440px, 70vh);
    overflow: auto;
    box-sizing: border-box;
    padding: 6px;
    font-size: 13px;
  }
  .pop.wide {
    width: 380px;
  }
  .pop:focus {
    outline: none;
  }
  .hd {
    font: 500 12px var(--sans);
    color: var(--dim);
    padding: 8px 8px 4px;
  }
  .opt {
    display: grid;
    grid-template-columns: 18px minmax(0, 1fr) auto;
    gap: 8px;
    align-items: baseline;
    width: 100%;
    text-align: left;
    padding: 7px 8px;
    border: 0;
    border-radius: 5px;
    background: none;
    color: var(--ink);
    font: inherit;
    cursor: pointer;
  }
  .opt:hover,
  .opt:focus-visible {
    background: var(--s3);
    outline: none;
  }
  .opt.sel {
    background: var(--seg-on);
  }
  .opt:disabled {
    cursor: default;
    opacity: 0.72;
  }
  .opt:disabled:hover {
    background: none;
  }
  .opt > span:nth-child(2) {
    min-width: 0;
  }
  .tick {
    color: var(--acc);
    font: 12px var(--mono);
  }
  .nm {
    display: block;
    font: 12.5px var(--mono);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sub {
    display: block;
    font: 12px var(--sans);
    color: var(--ink2);
    margin-top: 1px;
  }
  .sub.crit {
    color: var(--crit);
  }
  .sub.wait {
    color: var(--wait);
  }
  .sub.lim {
    font: 11.5px var(--mono);
    color: var(--dim);
  }
  .mt {
    font: 11px var(--mono);
    color: var(--dim);
    white-space: nowrap;
  }
  .note {
    margin: 0;
    padding: 6px 8px;
    font: 12px var(--sans);
    color: var(--dim);
  }
  .note.crit {
    color: var(--crit);
  }
  .ft {
    border-top: 1px solid var(--rule);
    margin-top: 6px;
    padding: 8px 8px 4px;
    font-size: 12px;
    color: var(--ink2);
    display: flex;
    gap: 8px 10px;
    align-items: center;
    flex-wrap: wrap;
  }
  .when-mode {
    margin: 2px 8px 8px;
  }
  .wgrid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0 8px;
  }
  .wf {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 4px 8px;
    font: 12px var(--sans);
    color: var(--ink2);
  }
  .wf input,
  .wf select {
    font: 12px var(--mono);
    background: var(--bg);
    color: var(--ink);
    border: 0;
    border-radius: 6px;
    padding: 6px 8px;
  }
  .ft .full {
    flex-basis: 100%;
  }
  .dim {
    color: var(--dim);
  }
  .pin {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 2px 2px 4px;
    padding: 0 10px;
    height: 32px;
    border-radius: 6px;
    background: var(--bg);
    font: 12px var(--mono);
    color: var(--ink);
  }
  .pin .ic {
    color: var(--dim);
  }
  .pin input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: 0;
    background: transparent;
    color: var(--ink);
    font: inherit;
    padding: 0;
    min-height: 0;
  }
  .pin input::placeholder {
    color: var(--dim);
  }
  .fld {
    padding: 4px 8px 8px;
    display: grid;
    gap: 4px;
  }
  .fld label {
    display: block;
    font: 500 12px var(--sans);
    color: var(--dim);
  }
  .fld .pin {
    margin: 0;
  }
  .chips {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
    padding: 4px 8px 6px;
  }
  .fld .chips {
    padding: 0 0 4px;
  }
  /* @tracon/ui's solid chip, as a rounder button. */
  .chip.pchip {
    font: 12px var(--mono);
    padding: 4px 9px;
    border: 0;
    border-radius: 12px;
    background: var(--s3);
    cursor: pointer;
    white-space: normal;
  }
  .pchip.sel {
    background: var(--seg-on);
    color: var(--ink);
  }
  .ready-in {
    border-top: 1px solid var(--rule);
    margin-top: 6px;
    padding: 6px 8px 4px;
    display: grid;
    gap: 4px;
  }
  .ready-in .note {
    padding: 0;
  }
  /* A start that failed: @tracon/ui's crit banner, flat, under the box. */
  .cmp > :global(.banner.cerr) {
    margin-top: 8px;
    font-size: 12px;
    background: var(--wash-crit);
    border-left: 0;
    box-shadow: inset 3px 0 0 var(--crit);
    border-radius: 0 6px 6px 0;
    overflow-wrap: anywhere;
  }
  .cmp > :global(.banner.cerr a) {
    color: inherit;
  }
  /* Light: hover a step down (the popover's own surface is its token's). */
  :global(:root[data-theme='light']) .seg:hover,
  :global(:root[data-theme='light']) .seg:focus-visible {
    filter: brightness(0.94);
  }
  :global(:root[data-theme='light']) .opt:hover,
  :global(:root[data-theme='light']) .pin,
  :global(:root[data-theme='light']) .pchip {
    background: var(--s2);
  }
  @media (prefers-color-scheme: light) {
    :global(:root:not([data-theme='dark'])) .seg:hover,
    :global(:root:not([data-theme='dark'])) .seg:focus-visible {
      filter: brightness(0.94);
    }
    :global(:root:not([data-theme='dark'])) .opt:hover,
    :global(:root:not([data-theme='dark'])) .pin,
    :global(:root:not([data-theme='dark'])) .pchip {
      background: var(--s2);
    }
  }
  :global(:root[data-theme='light']) .pchip.sel,
  :global(:root[data-theme='light']) .opt.sel {
    background: var(--seg-on);
  }
  @media (prefers-color-scheme: light) {
    :global(:root:not([data-theme='dark'])) .pchip.sel,
    :global(:root:not([data-theme='dark'])) .opt.sel {
      background: var(--seg-on);
    }
  }

  /* Phone: the segments wrap as pills with no arrows, usage leaves for the
     channel's popover, Start is a round button in the box's corner, and a
     popover is a sheet under the box. */
  @media (max-width: 700px) {
    .cbox {
      display: grid;
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .cbox > :global(.banner.cbanner) {
      grid-column: 1 / -1;
      grid-template-columns: 18px minmax(0, 1fr);
      padding: 9px 14px;
    }
    .cbox > :global(.banner.cbanner .lnk) {
      min-height: 44px;
      display: inline-flex;
    }
    .cta,
    .on-item {
      grid-column: 1;
      min-height: 56px;
      padding: 12px 8px 4px 14px;
      font-size: 16px;
    }
    .bar {
      display: contents;
    }
    .segrow {
      grid-column: 1 / -1;
      grid-row: auto;
      order: 3;
      padding: 6px 10px 10px;
      flex-wrap: wrap;
      gap: 6px;
    }
    .segs {
      display: contents;
    }
    .pl,
    .tag,
    .seg.static {
      display: none;
    }
    .seg,
    .seg.first,
    .seg.last {
      border-radius: 13px;
      padding: 0 11px;
    }
    .labels .bar {
      padding-top: 0;
    }
    .go {
      grid-column: 2;
      align-self: end;
      justify-content: center;
      width: 40px;
      height: 40px;
      min-height: 40px;
      padding: 0;
      border-radius: 50%;
      margin: 0 10px 2px 0;
    }
    .go .gl,
    .go .k {
      display: none;
    }
    .go .gs {
      display: inline;
    }
    .pops {
      height: auto;
    }
    .pop,
    .pop.wide {
      position: static;
      width: auto;
      max-width: none;
      max-height: none;
      margin: 6px 0 0;
    }
    .pin input,
    .fld input {
      font-size: 16px;
    }
  }
</style>
