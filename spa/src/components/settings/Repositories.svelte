<script lang="ts">
  import { Card, Help } from '@tracon/ui/svelte'
  import { dock } from '../../lib/dock'
  import { clock } from '../../lib/clock.svelte'
  import { formatAge } from '../../lib/format'
  import { ICON } from '../../lib/icons'
  import { onDestroy, tick } from 'svelte'
  import { api } from '../../lib/api'
  import { autogrow } from '../../lib/autogrow'
  import { router } from '../../lib/router.svelte'
  import { store } from '../../lib/store.svelte'
  import {
    acceptsUploads,
    blankForm,
    buildLine,
    canonical,
    problems,
    REPO_FIELDS,
    repoEdit,
    replayRepos,
    toEntry,
    toForm,
    words,
    type RepoForm,
  } from '../../lib/repos'
  import { saveOps } from '../../lib/config-form'
  import type { ConfigPatchResult, RepoEntry, RepoEnvironments, RepoEnvironmentsSaved, RepoImageBuild, RepoNodeBuild } from '../../lib/types'

  /** Settings' channel switcher: another channel's setups are left out
      of view (kept, and saved, as they were); this node's own entries, and
      one being added, stay. */
  let { channel: only = '' }: { channel?: string } = $props()
  let loaded = $state<RepoEnvironments | null>(null)
  let forms = $state<RepoForm[]>([])
  /** Entries removed here and not yet saved, each shown struck through
      where it was (before the form now at `at`) with an Undo. */
  let removing = $state<{ form: RepoForm; at: number }[]>([])
  /** The "changed on the node" banner, focused when a save meets it. */
  let banner = $state<HTMLElement | null>(null)
  // The table the forms were seeded from, and node.toml's version: a save
  // sends the whole table and names this version, never a later poll's.
  // Both come from one read of the repository list
  // (`GET /api/repos/environments`): the channels' records and this node's
  // own entries, in the order the node resolves them. node.toml's `[[repo]]`
  // alone would miss every setup a channel holds.
  let seeded = $state<RepoEntry[]>([])
  let seededHash = ''
  /** The table as the node has it now, after a save met a newer version. */
  let current: { entries: RepoEntry[]; hash: string } | null = null

  let busy = $state('')
  let error = $state('')
  let note = $state('')
  /** The table changed on the node while it was being edited here. */
  let moved = $state(false)
  let fieldErrors = $state<Record<string, string[]>>({})

  const edit = $derived(repoEdit(seeded, forms))
  const ops = $derived(edit.ops)
  const dirty = $derived(ops.length > 0)
  const invalid = $derived(problems(forms))

  /** The list's entries, in the shape the form reads. */
  const listed = (environments: RepoEnvironments): RepoEntry[] =>
    environments.entries.map(({ entry }) => ({ ...entry, prepare: entry.prepare ?? [], egress: entry.egress ?? [] }))

  function seed(environments: RepoEnvironments) {
    seeded = listed(environments)
    seededHash = environments.hash
    forms = seeded.map((entry, origin) => ({ ...toForm(entry), origin }))
    removing = []
    moved = false
    current = null
    fieldErrors = {}
  }

  function entryErrors(index: number): string[] {
    return Object.entries(fieldErrors)
      .filter(([key]) => key === `repo[${index}]` || key.startsWith(`repo[${index}].`))
      .flatMap(([, messages]) => messages)
  }
  const presets = $derived(loaded?.presets ?? [])
  const building = $derived(
    (loaded?.entries.some((item) => item.builds.some((build) => build.status === 'building')) ?? false) ||
      loaded?.tools?.busy === true ||
      loaded?.tools?.build?.status === 'building',
  )

  // The form is seeded from the node once, and again only after a save: a
  // poll for build progress must never overwrite what is being typed.
  async function load(reseed: boolean) {
    try {
      const environments = await api.repoEnvironments()
      if (reseed) seed(environments)
      loaded = environments
      error = ''
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    }
  }
  void load(true)

  $effect(() => {
    if (!building) return
    const timer = setInterval(() => void load(false), 2000)
    return () => clearInterval(timer)
  })

  function builds(path: string): RepoImageBuild[] {
    return loaded?.entries.find((item) => item.entry.path === path)?.builds ?? []
  }

  function refusalOf(path: string) {
    return loaded?.entries.find((item) => item.entry.path === path)?.refused ?? null
  }

  // How one node's builds of a channel's repository stand.
  function nodeBuildLine(built: RepoNodeBuild) {
    switch (built.state) {
      case 'built':
        return 'built'
      case 'rebuilding':
        return built.step ? `rebuilding (${built.step})` : 'rebuilding'
      case 'failed':
        return built.step ? `failed at ${built.step}` : 'failed'
      case 'no_builder':
        return 'does not build here: its runtime cannot build images'
      default:
        return built.away ? 'pending: the node is away' : 'pending'
    }
  }

  /** Whether the switcher's channel shows this entry: its own, this node's, or a new one. */
  function shownHere(form: RepoForm): boolean {
    const owner = channelOf(form.path)
    return !only || !form.path || !owner || owner.name === only
  }

  function channelOf(path: string) {
    return loaded?.entries.find((item) => item.entry.path === path)?.channel ?? null
  }

  /** An entry's row tone: a failed or refused build, one building, one ready, or none yet. */
  function entryTone(built: RepoImageBuild[], refused: string | null, unbuilt: unknown[]) {
    if (refused || unbuilt.length || built.some((b) => b.status === 'failed')) return 'crit'
    if (built.some((b) => b.status === 'building')) return 'run'
    return built.length ? 'ok' : 'none'
  }

  function unbuiltOf(path: string) {
    return loaded?.entries.find((item) => item.entry.path === path)?.unbuilt ?? []
  }

  // Each change is its own operation on `[[repo]]`: an entry removed,
  // added or moved, a field of one set or taken out. Off the node's machine
  // the node confirms the save with a passkey that names the keys.
  async function save() {
    if (busy || invalid.length || !ops.length) return
    busy = 'save'
    note = ''
    error = ''
    fieldErrors = {}
    // `repo` itself: an entry being added has no index the node can name.
    const keys = ['repo', ...forms.flatMap((_, i) => [`repo[${i}]`, ...REPO_FIELDS.map((name) => `repo[${i}].${name}`)])]
    // The whole table goes, a channel's entries with this node's own: the
    // node signs a channel's change as its record and writes only its own
    // to node.toml.
    let saved: RepoEnvironmentsSaved | null = null
    const outcome = await saveOps(
      async (hash) => {
        saved = await api.saveRepoEnvironments(forms.map(toEntry), hash)
        return saved as unknown as ConfigPatchResult
      },
      seededHash,
      ops,
      keys,
      edit.screen,
    )
    try {
      if (outcome.kind === 'saved') {
        const forwarded = (saved as RepoEnvironmentsSaved | null)?.forwarded ?? []
        await load(true)
        void store.refreshRestart()
        note = forwarded.length
          ? `Sent for confirmation: ${forwarded.join(', ')}. A change to a channel’s setup applies once the operator confirms it on a node that holds the operator key.`
          : 'Saved. It applies to the next session and the next check; no restart.'
      } else if (outcome.kind === 'conflict') {
        await reread()
      } else if (outcome.kind === 'refused') {
        const { repo: added = [], ...placed } = outcome.fields
        fieldErrors = placed
        error = [...added, ...outcome.general].join(' ') || 'Refused: the entries it is about are marked.'
      } else {
        error = outcome.message
      }
    } finally {
      busy = ''
    }
  }

  // The table moved under the forms. If the table itself did not, the edits
  // apply as they are to the version now; if it did, the operator decides.
  async function reread() {
    const environments = await api.repoEnvironments()
    loaded = environments
    const now = listed(environments)
    if (canonical(now) === canonical(seeded)) {
      seededHash = environments.hash
      note = 'node.toml changed elsewhere since this was read; the repository table did not. Save again to apply your edits.'
      return
    }
    current = { entries: now, hash: environments.hash }
    moved = true
    await tick()
    banner?.scrollIntoView({ block: 'center' })
    banner?.focus()
  }

  /** Carry these edits onto the table as the node has it now: only the
      fields changed here are replayed, so nobody else's change is undone,
      an entry the node added stays, and one it removed is named. */
  function keepMine() {
    if (!current) return
    const out = replayRepos(seeded, forms, current.entries)
    seeded = current.entries
    seededHash = current.hash
    forms = out.forms
    current = null
    moved = false
    const said = ['Your edits now apply to the table as the node has it. Review and save.']
    if (out.removed.length) said.push(`Removed on the node, so your edits to them were dropped: ${out.removed.join(', ')}.`)
    if (out.clashes.length) said.push(`Changed on the node too; saving writes yours: ${out.clashes.join('; ')}.`)
    note = said.join(' ')
  }

  function move(from: number, to: number) {
    const next = [...forms]
    const [entry] = next.splice(from, 1)
    next.splice(to, 0, entry)
    forms = next
  }

  // A repository whose nodes' entries disagree, or whose channel could not
  // be told, waits for the operator's choice.
  let keepChannel = $state<Record<string, string>>({})

  function nodeName(id: string): string {
    if (id === store.node?.id) return 'this node'
    return store.nodes.find((node) => node.id === id)?.name ?? 'a node not seen lately'
  }

  function setupLine(entry: RepoEntry | null | undefined): string {
    if (!entry) return 'no setup'
    const parts: string[] = []
    if (entry.build?.length) parts.push(`${entry.build.length} build step${entry.build.length === 1 ? '' : 's'}`)
    else if (entry.dockerfile) parts.push(`builds ${entry.dockerfile}`)
    if (entry.prepare?.length) parts.push(`${entry.prepare.length} prepare`)
    parts.push(entry.checks?.length ? `checks: ${entry.checks.join(', ')}` : 'no checks')
    if (entry.egress?.length) parts.push(`egress ${entry.egress.join(', ')}`)
    return parts.join(' · ')
  }

  async function decline(repo: string, from: string) {
    if (busy) return
    busy = `decline:${repo}`
    note = ''
    try {
      await api.declineRepoWaiting({ repo, from })
      note = `The change ${nodeName(from)} made to ${repo} is declined.`
      await load(false)
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
  }

  // This node's own change to a channel's setup, still waiting for the
  // operator on a node that holds the key.
  function forwardedOf(path: string) {
    return loaded?.forwarded?.find((item) => item.repo === path) ?? null
  }

  async function keep(repo: string, from: string | null, fallback: string | null | undefined) {
    if (busy) return
    const channel = (keepChannel[repo] || fallback || '').trim()
    if (!channel) {
      error = `Name the channel that owns ${repo}.`
      return
    }
    busy = `keep:${repo}`
    note = ''
    try {
      await api.resolveRepoWaiting({ repo, from, channel })
      note = `${repo} is now channel ${channel}'s.`
      await load(false)
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
  }

  async function buildTools() {
    if (busy) return
    busy = 'build:tools'
    note = ''
    try {
      await api.buildToolsImage()
      await new Promise((resolve) => setTimeout(resolve, 700))
      await load(false)
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
  }

  async function build(repo: string) {
    if (busy) return
    busy = `build:${repo}`
    note = ''
    try {
      await api.buildRepoEnvironment(repo)
      // The build's row appears a moment after the request is accepted.
      await new Promise((resolve) => setTimeout(resolve, 700))
      await load(false)
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
  }

  function add() {
    forms = [...forms, blankForm()]
  }

  // A removal is staged like any other edit: the entry stays in view, struck
  // through, until the save writes it or Undo puts it back.
  function remove(index: number) {
    removing = [...removing, { form: forms[index], at: index }]
    forms = forms.filter((_, at) => at !== index)
  }

  function undoRemove(item: { form: RepoForm; at: number }) {
    removing = removing.filter((r) => r !== item)
    const next = [...forms]
    next.splice(Math.min(item.at, next.length), 0, item.form)
    forms = next
  }

  function discard() {
    forms = seeded.map((entry, origin) => ({ ...toForm(entry), origin }))
    removing = []
    note = ''
    fieldErrors = {}
  }

  const leaving = 'Leave without saving your repository changes?'
  const unguard = router.guard(() => (dirty ? leaving : null))
  function beforeUnload(event: BeforeUnloadEvent) {
    if (!dirty) return
    event.preventDefault()
    event.returnValue = leaving
  }
  window.addEventListener('beforeunload', beforeUnload)
  onDestroy(() => {
    unguard()
    window.removeEventListener('beforeunload', beforeUnload)
  })

  const removedAt = (index: number) => removing.filter((r) => Math.min(r.at, forms.length) === index)
  const changes = $derived(`${ops.length} unsaved change${ops.length === 1 ? '' : 's'}`)
</script>

{#snippet removedRow(item: { form: RepoForm; at: number })}
  <div class="entry removed" data-removed={item.form.path}>
    <div class="line">
      <code><s>{item.form.path || 'new repository'}</s></code>
      <small>Will be removed when you save; its image and any managed clone stay until <code>tracon gc --apply</code>.</small>
      <button class="lnk" type="button" onclick={() => undoRemove(item)} disabled={busy !== ''}>Undo</button>
    </div>
  </div>
{/snippet}

<Card
  title="Repository environments"
  note="Image, checks and dependency setup per repository. Kept in node.toml so a candidate can't choose its own checks."
>
  {#if moved}
    <div class="held" role="alert" tabindex="-1" bind:this={banner}>
      <p>Changed on the node while you were editing.</p>
      <div class="form-acts">
        <button class="btn" type="button" onclick={keepMine} disabled={busy !== ''}>Keep my edits</button>
        <button class="lnk" type="button" onclick={() => void load(true)} disabled={busy !== ''}>Discard them and reload</button>
      </div>
    </div>
  {/if}

  {#if loaded?.waiting?.length}
    <div class="srow tone-wait waiting">
      <div class="grow">
      <p class="nm">Waiting for you</p><p class="body">Repository setups a channel will own, and changes to them.
        {#if loaded.holds_operator_key === false}Choose on a node that holds the operator key.{/if}</p>
      {#each loaded.waiting as item (item.repo)}
        {@const fallback = item.record?.channel ?? item.proposals.find((p) => p.channel)?.channel}
        <div class="choice">
          <code>{item.repo}</code> <small class="dim">{item.why}</small>
          {#if item.record}
            <div class="option">
              <span>The channel's ({item.record.channel}): {item.record.removed ? 'removed' : setupLine(item.record.entry)}</span>
              {#if loaded.holds_operator_key}
                <button class="lnk" type="button" disabled={busy !== ''} onclick={() => void keep(item.repo, null, fallback)}>Keep</button>
              {/if}
            </div>
          {/if}
          {#each item.proposals as proposal (`${proposal.edit ? 'edit' : 'entry'}:${proposal.node}`)}
            <div class="option">
              {#if proposal.edit}
                <span>Changed on {nodeName(proposal.node)}: {proposal.removed ? 'removed' : setupLine(proposal.entry)}</span>
                {#if loaded.holds_operator_key}
                  <button class="lnk" type="button" disabled={busy !== ''} onclick={() => void keep(item.repo, proposal.node, fallback)}>Confirm</button>
                  <button class="lnk d" type="button" disabled={busy !== ''} onclick={() => void decline(item.repo, proposal.node)}>Decline</button>
                {/if}
              {:else}
                <span>From {nodeName(proposal.node)}: {setupLine(proposal.entry)}</span>
                {#if loaded.holds_operator_key}
                  <button class="lnk" type="button" disabled={busy !== ''} onclick={() => void keep(item.repo, proposal.node, fallback)}>Keep</button>
                  <button class="lnk d" type="button" disabled={busy !== ''} onclick={() => void decline(item.repo, proposal.node)}>Decline</button>
                {/if}
              {/if}
            </div>
          {/each}
          {#if loaded.holds_operator_key}
            <label class="channel">
              <span>Channel</span>
              <input class="input mono" bind:value={keepChannel[item.repo]} placeholder={fallback ?? 'personal'} spellcheck="false" />
            </label>
          {/if}
        </div>
      {/each}
      </div>
    </div>
  {/if}

  {#if loaded?.forwarded?.some((item) => !forms.some((form) => form.path === item.repo))}
    <div class="srow waiting">
      <div class="grow">
      <p class="nm">Sent for confirmation</p><p class="body">Setups changed here that apply once the operator confirms them on a node that holds the operator key.</p>
      {#each loaded.forwarded.filter((item) => !forms.some((form) => form.path === item.repo)) as item (item.repo)}
        <div class="choice">
          <code>{item.repo}</code> <small class="dim">{item.removed ? 'removing it' : setupLine(item.entry)}{item.channel ? ` · channel ${item.channel}` : ''}</small>
        </div>
      {/each}
      </div>
    </div>
  {/if}

  {#if loaded?.tools}
    {@const tools = loaded.tools}
    {@const tone = tools.refused && !tools.busy ? 'crit' : tools.build?.status === 'building' || tools.busy ? 'run' : tools.image ? 'ok' : 'flat'}
    <div class="srow tools tone-{tone}">
        <div class="grow">
          <p class="nm">The node's tools image</p>
          <p class="body">
            {tools.steps.length} step{tools.steps.length === 1 ? '' : 's'} from <code>[sandbox] build</code> on the stock base{tools.hosts.length ? `, reaching ${tools.hosts.join(', ')}` : ''}.
            Every repository's image, and every session with no entry here, starts from it.
          </p>
          <div class="qrow-meta">
            <span>{tools.build ? buildLine(tools.build) : tools.busy ? 'tools image · building…' : 'tools image · not built · builds on first use'}</span>
            {#if tools.image}<span><code>{tools.image}</code></span>{/if}
          </div>
          {#if tools.refused && !tools.busy}<p class="note crit" role="alert">{tools.refused}</p>{/if}
          {#if tools.build?.status === 'failed' && tools.build.log_tail}
            <details><summary>Build output</summary><pre>{tools.build.log_tail}</pre></details>
          {/if}
        </div>
        {#if loaded.can_build}
          <div class="ra">
            <button class="lnk" type="button" onclick={() => void buildTools()} disabled={busy !== '' || tools.busy || tools.build?.status === 'building'}>
              {busy === 'build:tools' ? 'Starting…' : tools.build ? 'Build again' : 'Build now'}
            </button>
          </div>
        {/if}
    </div>
  {/if}

  {#if loaded}
    {#if forms.length === 0 && removing.length === 0}
      <p class="dim">None. Every repository uses the harness image and runs no required checks.</p>
    {:else if only && forms.length && forms.every((form) => !shownHere(form))}
      <p class="dim">None on {only}. Its repositories use the harness image and run no required checks.</p>
    {/if}
    {#each forms as form, index (index)}
      {@const built = builds(form.path)}
      {@const refused = refusalOf(form.path)}
      {@const unbuilt = unbuiltOf(form.path)}
      {@const owner = channelOf(form.path)}
      {@const uploads = acceptsUploads(words(form.egress), presets)}
      {#each removedAt(index) as item (item)}{@render removedRow(item)}{/each}
      {#if shownHere(form)}
      {@const tone = entryTone(built, refused, unbuilt)}
      <details class="entry" open={!form.path || forms.length <= 2}>
        <summary class="qrow gutter tone-{tone}">
          <span class="age">{built.length ? formatAge(built[0].finished_ms ?? built[0].started_ms, clock.now) : ''}</span>
          <span class="gi" aria-hidden="true">{ICON.repo}</span>
          <span class="ti"><code>{form.path || 'new repository'}</code></span>
          <small class="qrow-meta">
            {#if built.length}<span class="chip solid">{built.some((b) => b.status === 'failed') ? 'build failed' : built.some((b) => b.status === 'building') ? 'building' : 'image ready'}</span>{/if}
            <span>
            {form.source === 'dockerfile' ? `builds ${form.dockerfile || '…'}` : form.source === 'build' ? `build steps on the ${loaded.tools ? 'tools image' : 'base'}` : form.source === 'image' ? 'pinned image' : 'harness image'}{form.sessionEgress ? ' · registries open to sessions' : ''}{words(form.serviceVolumes).length ? ` · keeps ${words(form.serviceVolumes).join(', ')} data` : ''}{owner ? ` · ${owner.name}'s setup` : ''}</span>
          </small>
        </summary>
        {#if owner}
          <p class="dim owner">
            Channel {owner.name} owns this setup: every node that holds it runs the repository with it.
            {#if loaded.holds_operator_key === false}A save here is sent to a node that holds the operator key, and applies once its operator confirms it.{:else}A save signs it with the operator key and sends it to them.{/if}
          </p>
          {#if forwardedOf(form.path)}
            {@const sent = forwardedOf(form.path)}
            <p class="dim owner">
              Your change ({sent?.removed ? 'removing it' : setupLine(sent?.entry)}) waits for the operator on a node that holds the key.
            </p>
          {/if}
          {#if owner.nodes?.length}
            <ul class="node-builds">
              {#each owner.nodes as built (built.node)}
                <li class={built.state}>
                  <strong>{built.name || nodeName(built.node)}</strong>
                  {nodeBuildLine(built)}
                  {#if built.state === 'failed' && built.error}<pre>{built.error}</pre>{/if}
                </li>
              {/each}
            </ul>
          {/if}
        {/if}
        <div class="fgrid three">
          <label class="field s3">
            <span>Repository</span>
            <input class="input mono" bind:value={form.path} spellcheck="false" placeholder="github.com/owner/name, or /an/absolute/checkout" />
            <small>First match wins. <Help label="About repository matching">An absolute path is a repository root. A relative one matches the end of a path, so managed clones need no clone root.</Help></small>
          </label>

          <label class="field">
            <span>Image</span>
            <select class="select" bind:value={form.source}>
              <option value="dockerfile">Built from its Dockerfile</option>
              <option value="build">Build steps on the {loaded.tools ? "node's tools image" : 'stock base'}</option>
              <option value="image">Pinned by hand</option>
              <option value="harness">The harness image</option>
            </select>
            <small>
              {#if form.source === 'dockerfile'}From the default branch. Devcontainer hooks and services are ignored.
              {:else if form.source === 'build'}Run as root on {loaded.tools ? "the node's tools image" : 'the pinned base'}; sessions run as its user.
              {:else if form.source === 'image'}Digest-pinned; you keep it current.
              {:else}No project toolchain.{/if}
            </small>
          </label>
          {#if form.source === 'dockerfile'}
            <label class="field">
              <span>Dockerfile</span>
              <input class="input mono" bind:value={form.dockerfile} spellcheck="false" placeholder=".devcontainer/Dockerfile" />
            </label>
            <label class="field">
              <span>Build context</span>
              <input class="input mono" bind:value={form.context} spellcheck="false" placeholder="the Dockerfile's directory" />
            </label>
          {:else if form.source === 'build'}
            <label class="field s3">
              <span>Build steps</span>
              <textarea class="input mono grow" bind:value={form.build} use:autogrow={form.build} rows="2" spellcheck="false" placeholder="apt-get update&#10;apt-get install -y --no-install-recommends php8.5-gmp"></textarea>
              <small>One per line, each its own step. They reach only the registries below.</small>
            </label>
          {:else if form.source === 'image'}
            <label class="field s3">
              <span>Image</span>
              <input class="input mono" bind:value={form.image} spellcheck="false" placeholder="localhost/toolchain@sha256:…" />
            </label>
          {/if}

          <div class="field s3 sessions">
            <span>Required checks</span>
            <label class="toggle"><input type="checkbox" bind:checked={form.ownChecks} /> This repository runs required checks</label>
            {#if form.ownChecks}
              <textarea class="input mono grow" bind:value={form.checks} use:autogrow={form.checks} rows="2" spellcheck="false" placeholder="just check" aria-label="Required checks, one per line"></textarea>
              <small>One per line. Empty: no required checks.</small>
            {:else}
              <small>No checks run: there are no node-wide ones, and its reviews say so.</small>
            {/if}
          </div>

          <label class="field s3">
            <span>Preparation</span>
            <textarea class="input mono grow" bind:value={form.prepare} use:autogrow={form.prepare} rows="2" spellcheck="false" placeholder="cargo fetch --locked"></textarea>
            <small>One per line, before checks, with registries reachable. Checks run offline.</small>
          </label>

          <label class="field">
            <span>Registries</span>
            <input class="input mono" bind:value={form.egress} spellcheck="false" placeholder={presets.map(([name]) => name).join(' ')} />
            <small>Presets: {presets.map(([name]) => name).join(', ')} · or a host</small>
          </label>
          <label class="field">
            <span>Time limit (seconds)</span>
            <input class="input mono" type="number" min="1" bind:value={form.timeout} placeholder="node-wide" />
            <small>For preparation, and for each check.</small>
          </label>

          <label class="field s3">
            <span>Service data kept</span>
            <input class="input mono" bind:value={form.serviceVolumes} spellcheck="false" placeholder="postgres redis" />
            <small>Catalogue services whose data this repository keeps between sessions, each in a volume of its own. Reset it under Nodes › Service data. <Help label="About service data">A service not named here starts empty in every session. A kept volume survives sessions, and only you reset it; it goes with the repository's data once no entry names the repository.</Help></small>
          </label>

          <div class="field s3 sessions">
            <label class="toggle"><input type="checkbox" bind:checked={form.sessionEgress} /> Open these registries to this repository's sessions</label>
            <small>Lets an agent install dependencies. <Help label="About session registries">Sessions run what a model decides; anything reachable that accepts uploads can receive them.</Help></small>
            {#if form.sessionEgress && uploads.length}
              <p class="note">{uploads.join(', ')} reach{uploads.length === 1 ? 'es' : ''} GitHub, which accepts uploads.</p>
            {/if}
          </div>
        </div>

        {#each entryErrors(index) as message (message)}<p class="note crit" role="alert">{message}</p>{/each}
        {#if refused}<p class="note crit" role="alert">Refused on this node: {refused}</p>{/if}
        {#each unbuilt as note (note.repo_path)}
          <p class="note crit" role="alert">
            Not built{built.length > 1 || unbuilt.length > 1 ? ` (${note.repo_path})` : ''}: {note.reason}{note.using ? ` · runs keep using ${note.using}` : ''}
          </p>
        {/each}

        {#if built.length}
          <div class="srows builds">
            {#each built as item (item.id)}
              <div class="srow tone-{item.status === 'failed' ? 'crit' : item.status === 'building' ? 'run' : 'ok'}">
                <div class="grow">
                <div class="qrow-meta"><span><code>{item.repo_path}</code></span><span>{buildLine(item)}</span></div>
                {#each item.warnings as command (command)}
                  <small class="note">The image has no tool for <code>{command}</code>.</small>
                {/each}
                {#if item.status === 'failed' && item.log_tail}
                  <details><summary>Build output</summary><pre>{item.log_tail}</pre></details>
                {/if}
                </div>
                {#if item.kind === 'base' && loaded.can_build}
                  <div class="ra">
                    <button class="lnk" type="button" onclick={() => void build(item.repo_path)} disabled={busy !== '' || item.status === 'building'}>
                      {busy === `build:${item.repo_path}` ? 'Starting…' : 'Build again'}
                    </button>
                  </div>
                {/if}
              </div>
            {/each}
          </div>
        {:else if (form.source === 'dockerfile' || form.source === 'build') && form.path}
          <p class="dim">
            Not built · builds on first use.
            {#if loaded.can_build}
              <button class="lnk" type="button" onclick={() => void build(form.path)} disabled={busy !== '' || dirty}>
                {busy === `build:${form.path}` ? 'Starting…' : 'Build now'}
              </button>{#if dirty}<small> Save first.</small>{/if}
            {:else}
              This runtime cannot build images.
            {/if}
          </p>
        {/if}

        <div class="form-acts entry-foot">
          {#if forms.length > 1}
            <button class="lnk" type="button" onclick={() => move(index, index - 1)} disabled={index === 0 || busy !== ''} aria-label="Move {form.path || 'this entry'} up">Move up</button>
            <button class="lnk" type="button" onclick={() => move(index, index + 1)} disabled={index === forms.length - 1 || busy !== ''} aria-label="Move {form.path || 'this entry'} down">Move down</button>
          {/if}
          <button class="lnk d" type="button" onclick={() => remove(index)} disabled={busy !== ''}>Remove this entry</button>
        </div>
      </details>
      {/if}
    {/each}

    {#each removedAt(forms.length) as item (item)}{@render removedRow(item)}{/each}

    <div class="form-acts">
      <button class="lnk" type="button" onclick={add} disabled={busy !== ''}>+ Add a repository</button>
    </div>

    {#if dirty}
      <div class="savebar" role="region" aria-label="Unsaved repository changes" use:dock>
        <span class="count" class:bad={moved}>
          {moved ? `Not saved: node.toml changed; review and save · ${changes}` : changes}
        </span>
        <button class="btn p" type="button" onclick={() => void save()} disabled={busy !== '' || invalid.length > 0 || moved}>
          {busy === 'save' ? 'Saving…' : 'Save repositories'}
        </button>
        <button class="lnk" type="button" onclick={discard} disabled={busy !== ''}>Discard</button>
        {#if invalid.length}<small class="bad">{invalid[0]}</small>{/if}
      </div>
    {/if}
  {:else if !error}
    <p class="dim">Reading the repository table…</p>
  {/if}

  {#if error}<p class="note crit" role="alert">{error}</p>{/if}
  {#if note}<p class="note" role="status">{note}</p>{/if}
</Card>

<style>
  .entry { display: grid; gap: 12px; min-width: 0; }
  .entry > summary { cursor: pointer; list-style: none; --tone-ground: var(--s2); }
  .entry > summary::-webkit-details-marker { display: none; }
  .entry > summary code { font: 13px var(--mono); }
  .entry > summary .qrow-meta { grid-column: 3; }
  .entry[open] { padding-bottom: 12px; border-bottom: 1px solid var(--rule); }
  .entry > :not(summary) { margin-left: 14px; margin-right: 4px; }
  .entry-foot { margin-top: 4px; }
  .waiting .body, .tools .body { margin: 2px 0 6px; }
  .tools { margin-bottom: 12px; }
  .tools code { font: 12px var(--mono); overflow-wrap: anywhere; }
  .tools pre { white-space: pre-wrap; font-size: 11.5px; max-height: 12em; overflow: auto; }
  .waiting .option { display: flex; gap: 8px 14px; align-items: center; justify-content: space-between; flex-wrap: wrap; font-size: 12.5px; margin: 4px 0 0 12px; }
  .bad, .error { color: var(--crit); }
  .dim, .note, .error { margin: 0; font-size: 12.5px; }
  .dim { color: var(--dim); }
  .waiting .choice { margin: 6px 0; }
  .node-builds { list-style: none; margin: 4px 0 8px; padding: 0; font-size: 12.5px; }
  .node-builds li { margin: 2px 0; }
  .node-builds li.failed { color: var(--crit); }
  .node-builds li.pending, .node-builds li.rebuilding, .node-builds li.no_builder { color: var(--dim); }
  .node-builds pre { margin: 2px 0 0 12px; white-space: pre-wrap; font-size: 11.5px; max-height: 8em; overflow: auto; }
  .waiting .channel { display: flex; gap: 6px; align-items: center; margin: 4px 0 0 12px; font-size: 12.5px; }
  .removed { opacity: 0.75; }
  .removed .line { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 12px; }
  .removed code { font: 13px var(--mono); overflow-wrap: anywhere; }
  .savebar {
    position: sticky;
    bottom: 0;
    z-index: 1;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 14px;
    margin-top: 12px;
    padding: 10px 12px;
    background: var(--s2);
    border-top: 1px solid var(--line, var(--s1));
    border-radius: 4px;
  }
  .savebar .count { font-size: 12.5px; color: var(--ink2); }
</style>
