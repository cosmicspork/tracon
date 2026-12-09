<script lang="ts">
  // The node owns forge clones. A repository is chosen by its forge identity
  // (`host/owner/name`), and the node clones it when the session starts if it
  // has not yet. Other source enters only as files explicitly selected in the
  // browser and copied into a managed workspace; no operator machine path is
  // ever sent to the node. For a peer, `peer` names it: the forge identity is
  // all that is sent, the peer clones it with its own forge credential, and
  // this node's clones and uploads stay here, so neither is offered.
  import { onDestroy } from 'svelte'
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { managedFor, repoIdentity, repoLabel, repoMatches } from '../lib/repo'
  import type { ForgeList, ManagedRepo, RecentRepo } from '../lib/types'

  let {
    value = $bindable(''),
    workspaceId = $bindable<string | null>(null),
    channel = '',
    targetId = '',
    peer = null,
    nodeName = 'this node',
    onselect = undefined,
  }: {
    value?: string
    workspaceId?: string | null
    channel?: string
    targetId?: string
    peer?: string | null
    /** The runner's name, for "Recent on <node>". */
    nodeName?: string
    onselect?: (selection: { targetId: string; channel: string; repo: string; workspaceId: string | null }) => void
  } = $props()

  let recents = $state<RecentRepo[]>([])
  let managed = $state<ManagedRepo[]>([])
  let allManaged = $state<ManagedRepo[]>([])
  $effect(() => {
    if (peer !== null) return
    api
      .recentRepos()
      .then((d) => {
        recents = d.repos
        allManaged = d.managed
        // A managed clone that has run a session is already in the recents.
        managed = d.managed.filter((m) => !d.repos.some((r) => r.repo_path === m.repo_path))
      })
      .catch(() => {
        recents = []
        managed = []
      })
  })

  let browsing = $state(false)
  let forges = $state<ForgeList[] | null>(null)
  let loadingMore = $state<string | null>(null)
  let uploading = $state(false)
  let error = $state<string | null>(null)
  let query = $state('')
  // Not render state: it identifies the channel snapshot an async response is
  // allowed to install.
  let forgeGeneration = 0
  let active = true
  let selectionGeneration = 0
  onDestroy(() => {
    active = false
    selectionGeneration += 1
  })
  // A picker result is valid only for the node and channel it started under.
  // The parent may keep this component across a change of either, and an
  // in-flight browser request can still settle afterwards.
  $effect(() => {
    void targetId
    void channel
    selectionGeneration += 1
  })
  function selectRepository(repo: string, selectedWorkspace: string | null) {
    if (onselect) {
      onselect({ targetId, channel, repo, workspaceId: selectedWorkspace })
      return
    }
    value = repo
    workspaceId = selectedWorkspace
  }


  // A typed identity is a choice of its own: a listing can be partial, and a
  // peer is sent only the name, so `owner/name` or `host/owner/name` is
  // enough to start on.
  const typed = $derived(query.trim().includes('/') && !/\s/.test(query.trim()) ? query.trim() : null)
  // Only a recent repository that is still one of the node's clones is
  // offered: anything else (a host checkout an older session ran in) is not
  // a source a session can start from, so it is not shown at all rather than
  // shown as a choice that does nothing.
  const recentClones = $derived(
    recents.flatMap((r) => {
      const clone = allManaged.find((m) => m.repo_path === r.repo_path)
      return clone ? [{ recent: r, clone }] : []
    }),
  )
  const shownRecents = $derived(
    recentClones.filter(({ recent }) => repoMatches(query, repoLabel(recent.repo_path), recent.repo_path)),
  )
  // A forge repository already listed as recent here is not listed twice.
  const recentIds = $derived(new Set([...recentClones.map(({ clone }) => repoIdentity(clone)), ...managed.map((m) => repoIdentity(m))]))
  const shownForges = $derived(
    (forges ?? []).map((f) => ({
      ...f,
      repos: f.repos.filter((r) => !recentIds.has(repoIdentity(r)) && repoMatches(query, r.full_name, r.host)),
    })),
  )
  const shownManaged = $derived(managed.filter((m) => repoMatches(query, m.full_name, m.host)))
  const incomplete = $derived((forges ?? []).some((f) => !f.complete && !f.next_cursor && !f.error))
  $effect(() => {
    // A channel change re-scopes what the forges answer, so ask again.
    const requestChannel = channel
    const generation = ++forgeGeneration
    forges = null
    loadingMore = null
    if (requestChannel) void browse(requestChannel, generation)
    else browsing = false
  })

  async function browse(requestChannel: string, generation: number) {
    browsing = true
    error = null
    try {
      const response = await api.forgeRepos(requestChannel)
      if (generation !== forgeGeneration || requestChannel !== channel) return
      forges = response.forges
    } catch (e) {
      if (generation !== forgeGeneration || requestChannel !== channel) return
      error = e instanceof Error ? e.message : String(e)
      forges = []
    } finally {
      if (generation === forgeGeneration && requestChannel === channel) browsing = false
    }
  }

  async function loadMore(forge: ForgeList) {
    const cursor = forge.next_cursor
    const requestChannel = channel
    const generation = forgeGeneration
    if (!cursor || loadingMore) return
    loadingMore = forge.forge
    try {
      const response = await api.forgeRepos(requestChannel, forge.forge, cursor)
      if (generation !== forgeGeneration || requestChannel !== channel) return
      const page = response.forges.find((entry) => entry.forge === forge.forge)
      if (!page) throw new Error(`${forge.forge} did not return the requested repository page`)
      forges = (forges ?? []).map((existing) => {
        if (existing.forge !== forge.forge) return existing
        const known = new Set(existing.repos.map((repo) => repo.full_name))
        return {
          ...page,
          repos: [...existing.repos, ...page.repos.filter((repo) => !known.has(repo.full_name))],
        }
      })
    } catch (e) {
      if (generation !== forgeGeneration || requestChannel !== channel) return
      const message = e instanceof Error ? e.message : String(e)
      forges = (forges ?? []).map((existing) =>
        existing.forge === forge.forge ? { ...existing, complete: false, error: message } : existing,
      )
    } finally {
      if (generation === forgeGeneration && requestChannel === channel && loadingMore === forge.forge) {
        loadingMore = null
      }
    }
  }
  // Nothing is cloned here: the session clones what it names when it starts,
  // with the channel's forge credential, so choosing stays instant.
  function choose(r: { host: string; full_name: string }) {
    error = null
    selectRepository(repoIdentity(r), null)
    browsing = false
  }


  async function importFiles(event: Event) {
    const input = event.currentTarget as HTMLInputElement
    if (!input.files?.length || uploading) return
    const selection = selectionGeneration
    uploading = true
    error = null
    try {
      const imported = await api.importWorkspace(input.files)
      if (!active || selection !== selectionGeneration) return
      selectRepository('', imported.workspace_id)
      browsing = false
    } catch (e) {
      if (!active || selection !== selectionGeneration) return
      error = e instanceof Error ? e.message : String(e)
    } finally {
      if (active && selection === selectionGeneration) {
        input.value = ''
        uploading = false
      }
    }
  }
</script>

<label class="pin">
  <span class="ic" aria-hidden="true">{ICON.search}</span>
  <input
    bind:value={query}
    placeholder={peer === null ? 'owner/name or a path' : 'github.com/owner/name'}
    aria-label="Search repositories"
    spellcheck="false"
    onkeydown={(e) => {
      if (e.key === 'Enter' && typed) {
        e.preventDefault()
        selectRepository(typed, null)
      }
    }}
  />
</label>
{#if typed}
  <button type="button" class="opt" class:sel={value === typed} onclick={() => selectRepository(typed, null)}>
    <span class="tick">{value === typed ? ICON.check_mark : ''}</span>
    <span><span class="nm">{typed}</span><span class="sub">{peer === null ? 'as typed · clones on start' : `as typed · ${peer} clones it on start`}</span></span>
    <span class="mt">↵</span>
  </button>
{/if}

{#if peer === null && (shownRecents.length || shownManaged.length)}
  <div class="hd">Recent on {nodeName}</div>
  {#each shownRecents as { recent: r, clone } (r.repo_path)}
    {@const id = repoIdentity(clone)}
    <button type="button" class="opt" class:sel={value === id && !workspaceId} onclick={() => selectRepository(id, null)}>
      <span class="tick">{value === id && !workspaceId ? ICON.check_mark : ''}</span>
      <span><span class="nm">{repoLabel(r.repo_path, clone.full_name)}</span><span class="sub">cloned here · {r.sessions} session{r.sessions === 1 ? '' : 's'}</span></span>
      <span class="mt">{formatAge(r.last_used_ms, clock.now)}</span>
    </button>
  {/each}
  {#each shownManaged as m (m.repo_path)}
    {@const id = repoIdentity(m)}
    <button type="button" class="opt" class:sel={value === id && !workspaceId} onclick={() => selectRepository(id, null)}>
      <span class="tick">{value === id && !workspaceId ? ICON.check_mark : ''}</span>
      <span><span class="nm">{m.full_name}</span><span class="sub">{m.host} · cloned here</span></span>
      <span class="mt"></span>
    </button>
  {/each}
{/if}

{#if browsing && forges === null}
  <p class="note">Asking the forges…</p>
{:else if forges !== null && forges.length === 0}
  <p class="note">
    No forge credential is bound to {channel || 'this channel'} here, so no repositories are listed.
    <a class="lnk" href="/settings#channels">Add a GitHub or GitLab token in Settings › Channels.</a>
    {#if peer !== null}
      Type the repository above; {peer} clones it with its own credential, or anonymously.
    {/if}
  </p>
{:else if forges !== null}
  {#each shownForges as f (f.forge)}
    {#if f.repos.length || f.error || f.next_cursor}<div class="hd">{f.forge}</div>{/if}
    {#if f.error}
      <p class="note">{f.forge}: {f.error}</p>
    {/if}
    {#each f.repos as r (f.forge + r.full_name)}
      {@const id = repoIdentity(r)}
      <button type="button" class="opt" class:sel={value === id && !workspaceId} disabled={loadingMore !== null} onclick={() => choose(r)}>
        <span class="tick">{value === id && !workspaceId ? ICON.check_mark : ''}</span>
        <span
          ><span class="nm">{r.full_name}</span><span class="sub"
            >{r.host}{r.private ? ' · private' : ''} · {managedFor(id, allManaged) ? 'cloned here' : peer === null ? 'clones on start' : `${peer} clones it on start`}</span
          ></span
        >
        <span class="mt"></span>
      </button>
    {/each}
    {#if f.next_cursor}
      <button type="button" class="more" disabled={loadingMore !== null} onclick={() => loadMore(f)}>
        {loadingMore === f.forge
          ? `Loading ${f.forge} repositories…`
          : query
            ? `Load more ${f.forge} repositories to keep searching`
            : `Load more ${f.forge} repositories`}
      </button>
    {/if}
  {/each}
  {#if query && !typed && shownForges.every((f) => f.repos.length === 0) && shownRecents.length === 0 && shownManaged.length === 0}
    <p class="note">
      {(forges ?? []).some((f) => f.next_cursor)
        ? 'No match yet · load more'
        : (forges ?? []).some((f) => !f.complete)
          ? 'No match · listing incomplete: type owner/name'
          : 'No repository matches'}
    </p>
  {/if}
{/if}
{#if error}
  <p class="note crit">{error}</p>
{/if}

<div class="ft">
  {#if peer === null}
    <span class="ic" aria-hidden="true">{ICON.upload_folder}</span>
    <label class="lnk upload">
      {uploading ? 'Copying selected files…' : workspaceId ? 'Uploaded folder chosen · upload another' : 'Upload a folder instead'}
      <input type="file" multiple webkitdirectory onchange={importFiles} disabled={uploading} />
    </label>
  {:else}
    <span>{peer} is sent the name only; uploads stay on this node.</span>
  {/if}
  {#if incomplete}<span class="dim">listing may be partial: type owner/name</span>{/if}
</div>

<style>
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
  }
  .pin input::placeholder {
    color: var(--dim);
  }
  .hd {
    font: 10px var(--mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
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
    border-radius: 5px;
    background: none;
    border: 0;
    color: var(--ink);
    cursor: pointer;
    font: inherit;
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
  .tick {
    color: var(--acc);
    font: 12px var(--mono);
  }
  .opt > span:nth-child(2) {
    min-width: 0;
  }
  .nm {
    font: 12.5px var(--mono);
    display: block;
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
  .mt {
    font: 11px var(--mono);
    color: var(--dim);
  }
  .more {
    display: block;
    width: 100%;
    padding: 6px 8px;
    background: none;
    border: 0;
    color: var(--acc);
    font: 12.5px var(--sans);
    cursor: pointer;
    text-align: left;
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
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .ft .lnk {
    font-size: 12px;
  }
  .ft .dim {
    color: var(--dim);
  }
  .ft .ic {
    font-family: var(--mono);
    color: var(--dim);
  }
  .upload {
    cursor: pointer;
  }
  .upload input {
    position: absolute;
    width: 1px;
    height: 1px;
    opacity: 0;
    overflow: hidden;
  }
  :global(:root[data-theme='light']) .opt:hover {
    background: var(--s2);
  }
  @media (prefers-color-scheme: light) {
    :global(:root:not([data-theme='dark'])) .opt:hover {
      background: var(--s2);
    }
  }
</style>
