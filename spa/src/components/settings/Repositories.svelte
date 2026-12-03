<script lang="ts">
  import { dock } from '../../lib/dock'
  import Help from '../Help.svelte'
  import Card from './Card.svelte'
  import DecidedOffer from './DecidedOffer.svelte'
  import RecipeOffers from './RecipeOffers.svelte'
  import { onDestroy, tick } from 'svelte'
  import { api } from '../../lib/api'
  import { autogrow } from '../../lib/autogrow'
  import { router } from '../../lib/router.svelte'
  import { store } from '../../lib/store.svelte'
  import { forgeIdentity, offerResultLine, offerTargets } from '../../lib/recipes'
  import {
    acceptsUploads,
    blankForm,
    buildLine,
    canonical,
    problems,
    REPO_FIELDS,
    repoEdit,
    replayRepos,
    toForm,
    words,
    writtenRepos,
    type RepoForm,
  } from '../../lib/repos'
  import { saveOps } from '../../lib/config-form'
  import type { RecipeOffer, RecipeOfferResult, RepoEntry, RepoEnvironments, RepoImageBuild } from '../../lib/types'

  let loaded = $state<RepoEnvironments | null>(null)
  /** Every offer the inbox read: each entry shows the one decided onto it. */
  let offers = $state<RecipeOffer[]>([])
  let forms = $state<RepoForm[]>([])
  /** Entries removed here and not yet saved, each shown struck through
      where it was (before the form now at `at`) with an Undo. */
  let removing = $state<{ form: RepoForm; at: number }[]>([])
  /** The "changed on the node" banner, focused when a save meets it. */
  let banner = $state<HTMLElement | null>(null)
  // The table the forms were seeded from, and its file's version: a save
  // edits entries where they were in it and names this version, never a
  // later poll's. Both come from one read of node.toml (`GET /api/config`),
  // so the indices the save names are that version's; the repository list
  // (`/api/repos/environments`) is read only for builds and holds.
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

  async function seed() {
    const cfg = await api.config()
    seeded = writtenRepos(cfg.document)
    seededHash = cfg.hash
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
    loaded?.entries.some((item) => item.builds.some((build) => build.status === 'building')) ?? false,
  )

  // The form is seeded from the node once, and again only after a save: a
  // poll for build progress must never overwrite what is being typed.
  async function load(reseed: boolean) {
    try {
      const [environments] = await Promise.all([api.repoEnvironments(), reseed ? seed() : null])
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

  function holdOf(path: string) {
    return loaded?.entries.find((item) => item.entry.path === path)?.hold ?? null
  }

  function refusalOf(path: string) {
    return loaded?.entries.find((item) => item.entry.path === path)?.refused ?? null
  }

  function channelOf(path: string) {
    return loaded?.entries.find((item) => item.entry.path === path)?.channel ?? null
  }

  function unbuiltOf(path: string) {
    return loaded?.entries.find((item) => item.entry.path === path)?.unbuilt ?? []
  }

  async function startHeld(path: string, lendingHash: string) {
    if (busy) return
    busy = `start:${path}`
    note = ''
    try {
      const started = await api.startHeldBuild(path, lendingHash)
      note = started.building ? 'Building with the offered preparation now.' : 'Released: the next session or check builds it.'
      await load(false)
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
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
    const outcome = await saveOps((hash, o) => api.patchConfig(hash, o), seededHash, ops, keys, edit.screen)
    try {
      if (outcome.kind === 'saved') {
        await load(true)
        void store.refreshRestart()
        note = 'Saved to node.toml. It applies to the next session and the next check; no restart.'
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

  // node.toml moved under the forms. If the table itself did not, the edits
  // apply as they are to the version now; if it did, the operator decides.
  async function reread() {
    const cfg = await api.config()
    const now = writtenRepos(cfg.document)
    if (canonical(now) === canonical(seeded)) {
      seededHash = cfg.hash
      note = 'node.toml changed elsewhere since this was read; the repository table did not. Save again to apply your edits.'
      return
    }
    current = { entries: now, hash: cfg.hash }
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

  // Offering an entry's recipe to channel co-members. Only a saved entry is
  // offered: the node reads it from its own table.
  const targets = $derived(offerTargets(store.channels, store.nodes, store.node?.id ?? ''))
  let offering = $state<string | null>(null)
  let offerChannel = $state('')
  let offerNodes = $state<string[]>([])
  let offerRepo = $state('')
  let offerNote = $state('')
  let offerResults = $state<RecipeOfferResult[]>([])
  const offerPeers = $derived(targets.find((target) => target.channel === offerChannel)?.peers ?? [])

  function startOffer(path: string) {
    offering = offering === path ? null : path
    offerChannel = targets[0]?.channel ?? ''
    offerNodes = (targets[0]?.peers ?? []).map((peer) => peer.id)
    offerRepo = forgeIdentity(path) ?? ''
    offerNote = ''
    offerResults = []
  }

  function chooseChannel(channel: string) {
    offerChannel = channel
    offerNodes = (targets.find((target) => target.channel === channel)?.peers ?? []).map((peer) => peer.id)
  }

  async function sendOffer(path: string) {
    if (busy || !offerChannel || !offerNodes.length) return
    busy = `offer:${path}`
    error = ''
    try {
      const sent = await api.offerRecipe({
        path,
        repo: offerRepo.trim() || undefined,
        channel: offerChannel,
        to_nodes: offerNodes,
        note: offerNote.trim() || undefined,
      })
      offerResults = sent.results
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
      <div class="acts">
        <button class="btn" type="button" onclick={keepMine} disabled={busy !== ''}>Keep my edits</button>
        <button class="lnk" type="button" onclick={() => void load(true)} disabled={busy !== ''}>Discard them and reload</button>
      </div>
    </div>
  {/if}

  <RecipeOffers bind:offers onaccepted={() => void load(true)} />

  {#if loaded?.waiting?.length}
    <div class="waiting">
      <p><strong>Waiting for you</strong>: repository setups a channel will own.
        {#if loaded.holds_operator_key === false}Choose on a node that holds the operator key.{/if}</p>
      {#each loaded.waiting as item (item.repo)}
        {@const fallback = item.record?.channel ?? item.proposals.find((p) => p.channel)?.channel}
        <div class="choice">
          <code>{item.repo}</code> <small class="dim">{item.why}</small>
          {#if item.record}
            <div class="option">
              <span>The channel's ({item.record.channel}): {item.record.removed ? 'removed' : setupLine(item.record.entry)}</span>
              {#if loaded.holds_operator_key}
                <button class="btn" type="button" disabled={busy !== ''} onclick={() => void keep(item.repo, null, fallback)}>Keep</button>
              {/if}
            </div>
          {/if}
          {#each item.proposals as proposal (proposal.node)}
            <div class="option">
              <span>From {nodeName(proposal.node)}: {setupLine(proposal.entry)}</span>
              {#if loaded.holds_operator_key}
                <button class="btn" type="button" disabled={busy !== ''} onclick={() => void keep(item.repo, proposal.node, fallback)}>Keep</button>
              {/if}
            </div>
          {/each}
          {#if loaded.holds_operator_key}
            <label class="channel">
              <span>Channel</span>
              <input bind:value={keepChannel[item.repo]} placeholder={fallback ?? 'personal'} spellcheck="false" />
            </label>
          {/if}
        </div>
      {/each}
    </div>
  {/if}

  {#if loaded}
    {#if forms.length === 0 && removing.length === 0}
      <p class="dim">None. Every repository uses the harness image and runs no required checks.</p>
    {/if}
    {#each forms as form, index (index)}
      {@const built = builds(form.path)}
      {@const hold = holdOf(form.path)}
      {@const refused = refusalOf(form.path)}
      {@const unbuilt = unbuiltOf(form.path)}
      {@const owner = channelOf(form.path)}
      {@const uploads = acceptsUploads(words(form.egress), presets)}
      {#each removedAt(index) as item (item)}{@render removedRow(item)}{/each}
      <details class="entry" open={!form.path || forms.length <= 2}>
        <summary>
          <code>{form.path || 'new repository'}</code>
          <small>
            {form.source === 'dockerfile' ? `builds ${form.dockerfile || '…'}` : form.source === 'build' ? 'build steps on the base' : form.source === 'image' ? 'pinned image' : 'harness image'}{form.sessionEgress ? ' · registries open to sessions' : ''}{words(form.serviceVolumes).length ? ` · keeps ${words(form.serviceVolumes).join(', ')} data` : ''}{owner ? ` · ${owner.name}'s setup` : ''}
          </small>
          <DecidedOffer {offers} path={form.path} part="latest" />
        </summary>
        <DecidedOffer {offers} path={form.path} part="history" />
        {#if owner}
          <p class="dim owner">
            Channel {owner.name} owns this setup: every node that holds it runs the repository with it.
            {#if loaded.holds_operator_key === false}Change it on a node that holds the operator key; a save here is refused.{:else}A save signs it with the operator key and sends it to them.{/if}
          </p>
        {/if}
        <div class="grid">
          <label class="wide">
            <span>Repository</span>
            <input bind:value={form.path} spellcheck="false" placeholder="github.com/owner/name, or /an/absolute/checkout" />
            <small>First match wins. <Help label="About repository matching">An absolute path is a repository root. A relative one matches the end of a path, so managed clones need no clone root.</Help></small>
          </label>

          <label>
            <span>Image</span>
            <select bind:value={form.source} >
              <option value="dockerfile">Built from its Dockerfile</option>
              <option value="build">Build steps on the stock base</option>
              <option value="image">Pinned by hand</option>
              <option value="harness">The harness image</option>
            </select>
            <small>
              {#if form.source === 'dockerfile'}From the default branch. Devcontainer hooks and services are ignored.
              {:else if form.source === 'build'}Run as root on the pinned base; sessions run as its user.
              {:else if form.source === 'image'}Digest-pinned; you keep it current.
              {:else}No project toolchain.{/if}
            </small>
          </label>
          {#if form.source === 'dockerfile'}
            <label>
              <span>Dockerfile</span>
              <input bind:value={form.dockerfile} spellcheck="false" placeholder=".devcontainer/Dockerfile" />
            </label>
            <label>
              <span>Build context</span>
              <input bind:value={form.context} spellcheck="false" placeholder="the Dockerfile's directory" />
            </label>
          {:else if form.source === 'build'}
            <label class="wide">
              <span>Build steps</span>
              <textarea class="grow" bind:value={form.build} use:autogrow={form.build} rows="2" spellcheck="false" placeholder="apt-get update&#10;apt-get install -y --no-install-recommends php8.5-gmp"></textarea>
              <small>One per line, each its own step. They reach only the registries below.</small>
            </label>
          {:else if form.source === 'image'}
            <label class="wide">
              <span>Image</span>
              <input bind:value={form.image} spellcheck="false" placeholder="localhost/toolchain@sha256:…" />
            </label>
          {/if}

          <div class="wide sessions">
            <span class="heading">Required checks</span>
            <label class="opt-check"><input type="checkbox" bind:checked={form.ownChecks} /> This repository runs required checks</label>
            {#if form.ownChecks}
              <textarea class="grow" bind:value={form.checks} use:autogrow={form.checks} rows="2" spellcheck="false" placeholder="just check" aria-label="Required checks, one per line"></textarea>
              <small>One per line. Empty: no required checks.</small>
            {:else}
              <small>No checks run: there are no node-wide ones, and its reviews say so.</small>
            {/if}
          </div>

          <label class="wide">
            <span>Preparation</span>
            <textarea class="grow" bind:value={form.prepare} use:autogrow={form.prepare} rows="2" spellcheck="false" placeholder="cargo fetch --locked"></textarea>
            <small>One per line, before checks, with registries reachable. Checks run offline.</small>
          </label>

          <label>
            <span>Registries</span>
            <input bind:value={form.egress} spellcheck="false" placeholder={presets.map(([name]) => name).join(' ')} />
            <small>Presets: {presets.map(([name]) => name).join(', ')} · or a host</small>
          </label>
          <label>
            <span>Time limit (seconds)</span>
            <input type="number" min="1" bind:value={form.timeout} placeholder="node-wide" />
            <small>For preparation, and for each check.</small>
          </label>

          <label class="wide">
            <span>Service data kept</span>
            <input bind:value={form.serviceVolumes} spellcheck="false" placeholder="postgres redis" />
            <small>Catalogue services whose data this repository keeps between sessions, each in a volume of its own. Reset it under System › Service data. <Help label="About service data">A service not named here starts empty in every session. A kept volume survives sessions, and only you reset it; it goes with the repository's data once no entry names the repository.</Help></small>
          </label>

          <div class="wide sessions">
            <label class="opt-check"><input type="checkbox" bind:checked={form.sessionEgress} /> Open these registries to this repository's sessions</label>
            <small>Lets an agent install dependencies. <Help label="About session registries">Sessions run what a model decides; anything reachable that accepts uploads can receive them.</Help></small>
            {#if form.sessionEgress && uploads.length}
              <p class="caution">{uploads.join(', ')} reach{uploads.length === 1 ? 'es' : ''} GitHub, which accepts uploads.</p>
            {/if}
          </div>
        </div>

        {#each entryErrors(index) as message (message)}<p class="error" role="alert">{message}</p>{/each}
        {#if refused}<p class="error" role="alert">Refused on this node: {refused}</p>{/if}
        {#each unbuilt as note (note.repo_path)}
          <p class="error" role="alert">
            Not built{built.length > 1 || unbuilt.length > 1 ? ` (${note.repo_path})` : ''}: {note.reason}{note.using ? ` · runs keep using ${note.using}` : ''}
          </p>
        {/each}

        {#if hold}
          <div class="held" role="status">
            <p>
              Held: a peer's recipe changed a preparation that gets {hold.credentials.join(', ')}. Start it to build; until
              then the last image is used.
            </p>
            <button class="btn p" type="button" onclick={() => void startHeld(form.path, hold.lending_hash)} disabled={busy !== '' || dirty}>
              {busy === `start:${form.path}` ? 'Starting…' : `Start the build, lending ${hold.credentials.join(', ')}`}
            </button>
          </div>
        {/if}
        {#if built.length}
          <ul class="builds">
            {#each built as item (item.id)}
              <li class:failed={item.status === 'failed'}>
                <span>{item.repo_path} · {buildLine(item)}</span>
                {#each item.warnings as command (command)}
                  <small class="caution">The image has no tool for <code>{command}</code>.</small>
                {/each}
                {#if item.status === 'failed' && item.log_tail}
                  <details><summary>Build output</summary><pre>{item.log_tail}</pre></details>
                {/if}
                {#if item.kind === 'base' && loaded.can_build}
                  <button class="lnk" type="button" onclick={() => void build(item.repo_path)} disabled={busy !== '' || item.status === 'building'}>
                    {busy === `build:${item.repo_path}` ? 'Starting…' : 'Build again'}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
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

        {#if offering === form.path}
          <div class="offer">
            <span class="heading">Offer this recipe</span>
            <small>
              Sends its Dockerfile, preparation, checks and registries. Not its image, credentials or path.
            </small>
            <div class="grid">
              <label>
                <span>Channel</span>
                <select value={offerChannel} onchange={(event) => chooseChannel(event.currentTarget.value)} disabled={busy !== ''}>
                  {#each targets as target (target.channel)}
                    <option value={target.channel}>{target.channel}</option>
                  {/each}
                </select>
              </label>
              <label>
                <span>Repository</span>
                <input bind:value={offerRepo} spellcheck="false" placeholder="from the checkout's origin" disabled={busy !== ''} />
                <small>Its forge identity, like github.com/owner/name.</small>
              </label>
              <div class="wide sessions">
                <span class="heading">To</span>
                {#each offerPeers as peer (peer.id)}
                  <label class="opt-check"><input type="checkbox" bind:group={offerNodes} value={peer.id} disabled={busy !== ''} /> {peer.name}</label>
                {/each}
              </div>
              <label class="wide">
                <span>Note</span>
                <input bind:value={offerNote} placeholder="optional, shown with the offer" disabled={busy !== ''} />
              </label>
            </div>
            <div class="acts">
              <button class="btn p" type="button" onclick={() => void sendOffer(form.path)} disabled={busy !== '' || !offerNodes.length}>
                {busy === `offer:${form.path}` ? 'Offering…' : 'Offer'}
              </button>
            </div>
            {#if offerResults.length}
              <ul class="builds">
                {#each offerResults as result (result.node)}
                  <li class:failed={result.state === 'refused'}><span>{offerResultLine(result)}</span></li>
                {/each}
              </ul>
            {/if}
          </div>
        {/if}

        <div class="acts">
          {#if targets.length && form.path && !dirty}
            <button class="lnk" type="button" onclick={() => startOffer(form.path)} disabled={busy !== ''}>
              {offering === form.path ? 'Do not offer' : 'Offer to…'}
            </button>
          {/if}
          {#if forms.length > 1}
            <button class="lnk" type="button" onclick={() => move(index, index - 1)} disabled={index === 0 || busy !== ''} aria-label="Move {form.path || 'this entry'} up">Move up</button>
            <button class="lnk" type="button" onclick={() => move(index, index + 1)} disabled={index === forms.length - 1 || busy !== ''} aria-label="Move {form.path || 'this entry'} down">Move down</button>
          {/if}
          <button class="lnk d" type="button" onclick={() => remove(index)} disabled={busy !== ''}>Remove this entry</button>
        </div>
      </details>
    {/each}

    {#each removedAt(forms.length) as item (item)}{@render removedRow(item)}{/each}

    <div class="acts">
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

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if note}<p class="note" role="status">{note}</p>{/if}
</Card>

<style>
  .entry { background: var(--s2); border-radius: 4px; padding: 10px 12px; display: grid; gap: 12px; }
  .entry > summary { cursor: pointer; display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 12px; }
  .entry > summary code { font: 13px var(--mono); overflow-wrap: anywhere; }
  .entry[open] > summary { margin-bottom: 12px; }
  .grid { display: grid; gap: 14px 16px; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); align-items: start; }
  .grid .wide { grid-column: 1 / -1; }
  label, .sessions { display: grid; gap: 5px; align-content: start; min-width: 0; }
  label > span:first-child, .heading { font: 500 11px var(--mono); letter-spacing: 0.08em; text-transform: uppercase; color: var(--ink2); }
  input:not([type='checkbox']), select, textarea {
    background: var(--s1);
    border: 0;
    border-radius: 4px;
    color: var(--ink);
    padding: 8px 10px;
    font: 13px var(--mono);
    min-width: 0;
  }
  input:not([type='checkbox']), select { min-height: 36px; }
  select { font-family: var(--sans); }
  input:disabled, select:disabled, textarea:disabled { opacity: 0.5; }
  label.opt-check { display: flex; align-items: center; gap: 6px; color: var(--ink); }
  small { font-size: 12.5px; color: var(--dim); }
  .builds { margin: 12px 0 0; padding: 0; list-style: none; display: grid; gap: 4px; }
  .builds li { display: grid; gap: 3px; justify-items: start; background: var(--s1); border-radius: 4px; padding: 6px 10px; font: 12px var(--mono); overflow-wrap: anywhere; }
  .builds li.failed > span { color: var(--crit); }
  .builds pre { margin: 6px 0 0; max-height: 240px; overflow: auto; white-space: pre-wrap; color: var(--ink2); }
  .builds details summary { cursor: pointer; color: var(--ink2); }
  .acts { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 14px; }
  .entry .acts { margin-top: 12px; }
  .offer { display: grid; gap: 8px; margin-top: 12px; background: var(--s1); border-radius: 4px; padding: 10px 12px; }
  .offer input:not([type='checkbox']), .offer select { background: var(--s2); }
  .held { display: grid; gap: 8px; justify-items: start; margin-top: 12px; background: var(--s1); border-left: 3px solid var(--wait); padding: 8px 10px; }
  .held p { margin: 0; font-size: 12.5px; }
  .caution { margin: 0; color: var(--wait); font-size: 12.5px; }
  .bad, .error { color: var(--crit); }
  .dim, .note, .error { margin: 0; font-size: 12.5px; }
  .dim { color: var(--dim); }
  .waiting { border: 1px solid var(--line, currentColor); border-radius: 6px; padding: 8px 10px; margin: 8px 0; }
  .waiting .choice { margin: 6px 0; }
  .waiting .option { display: flex; gap: 8px; align-items: center; justify-content: space-between; font-size: 12.5px; margin: 4px 0 0 12px; }
  .waiting .channel { display: flex; gap: 6px; align-items: center; margin: 4px 0 0 12px; font-size: 12.5px; }
  .note { color: var(--ok); }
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
