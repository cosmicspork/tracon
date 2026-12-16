<script lang="ts">
  import { Banner, Empty, Placeholder, SectionHeader } from '@tracon/ui/svelte'
  import { api } from '../lib/api'
  import ScopeRef from '../components/ScopeRef.svelte'
  import { autogrow } from '../lib/autogrow'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { defaultChannel, rememberChannel, rememberedChannel } from '../lib/channel'
  import { ICON } from '../lib/icons'
  import { memoryIcon } from '../lib/memories'
  import { store } from '../lib/store.svelte'
  import type { Memory } from '../lib/types'

  let channel = $state<string>('')
  let memories = $state<Memory[]>([])
  let error = $state<string | null>(null)
  let loaded = $state(false)
  let editingId = $state<string | null>(null)
  let draft = $state('')
  let busy = $state(false)
  let confirmingId = $state<string | null>(null)

  const channels = $derived(store.channels.map((c) => c.name))

  $effect(() => {
    if (!channel && channels.length)
      channel = defaultChannel({
        names: store.channels.filter((c) => !c.archived).map((c) => c.name),
        remembered: rememberedChannel(),
        nodeDefault: store.node?.default_channel,
      }) || channels[0]
  })

  // No single `state` filter covers "live": a promoted memory is as live as
  // an active one (the corpus recalls and injects both the same way), it
  // just carries the state promotion left it in rather than being rewritten
  // to "active". Fetch every state for the channel and keep only the two
  // that are actually live, leaving the promotion queue (candidate/proposed)
  // and rejected items out of this browse view.
  const LIVE_STATES = new Set(['active', 'promoted'])

  function load() {
    if (!channel) return
    loaded = false
    api
      .memories(channel)
      .then((d) => {
        memories = d.memories.filter((m) => LIVE_STATES.has(m.state))
        loaded = true
      })
      .catch((e) => {
        error = e instanceof Error ? e.message : String(e)
        loaded = true
      })
  }

  $effect(() => {
    void channel
    load()
  })

  function edit(m: Memory) {
    editingId = m.id
    confirmingId = null
    draft = m.body
    error = null
  }

  function cancel() {
    editingId = null
    draft = ''
  }

  async function save(id: string) {
    const body = draft.trim()
    if (!body) return
    busy = true
    error = null
    try {
      await api.editMemory(id, body)
      editingId = null
      load()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }

  // A delete is a tombstone in the channel's corpus: it reaches every node
  // that shares the channel and nothing brings the memory back.
  async function remove(id: string) {
    busy = true
    error = null
    try {
      await api.deleteMemory(id)
      confirmingId = null
      if (editingId === id) editingId = null
      load()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

<div class="page">
  <div class="phead">
    <h1 class="h4">Memories <b>{loaded ? memories.length : '…'} active on {channel || '…'}</b></h1>
    <span class="grow"></span>
    {#if channels.length > 1}
      <label class="pick"><span aria-hidden="true">{ICON.node_tool}</span>
        <select class="select" aria-label="Channel" bind:value={channel} onchange={() => rememberChannel(channel)}>
          {#each channels as c (c)}<option value={c}>{c}</option>{/each}
        </select>
      </label>
    {/if}
  </div>

  {#if error}
    <Banner tone="crit" icon={ICON.failed} role="alert"><strong>memories</strong> · {error}</Banner>
  {/if}

  <section class="lane">
    <SectionHeader variant="pill" detail={loaded ? memories.length : undefined} hint={`active and promoted · recalled by sessions on ${channel || '…'}`}>live</SectionHeader>
    {#if !loaded}
      <Placeholder what="memories" />
    {:else if memories.length === 0}
      <Empty>No active memories on {channel || 'this channel'}. Agents propose them in memory batches; promoted ones show here.</Empty>
    {:else}
      {#each memories as m (m.id)}
        {@const editing = editingId === m.id}
        <div class="qrow gutter tone-{editing ? 'run' : 'none'} mem">
          <span class="age">{formatAge(m.updated_ms, clock.now)}</span>
          <span class="gi" aria-hidden="true" title={m.kind}>{editing ? ICON.edit : memoryIcon(m.kind)}</span>
          <div>
            {#if editing}
              <form class="editor" onsubmit={(event) => { event.preventDefault(); void save(m.id) }}>
                <textarea class="input on-s1" bind:value={draft} use:autogrow={draft} spellcheck="false" aria-label="Memory body"></textarea>
                <div class="edit-acts">
                  <button class="btn" type="submit" disabled={busy || !draft.trim()}>Save</button>
                  <button class="lnk" type="button" disabled={busy} onclick={cancel}>Cancel</button>
                  <span class="note">{m.kind} · {m.scope} · saving reaches every node on {channel}</span>
                </div>
              </form>
            {:else}
              <div class="ti"><span class="tag">{m.kind}</span>{m.body}</div>
              <div class="qrow-meta">
                <span>{m.scope}</span>
                {#if m.scope_ref}<span>{#if m.scope === 'project'}<span class="i" aria-hidden="true">{ICON.repo}</span>{/if}<ScopeRef channel={m.channel} scope={m.scope} ref={m.scope_ref} /></span>{/if}
                <span>confidence {Math.round(m.confidence * 100)}%</span>
              </div>
            {/if}
          </div>
          {#if editing}
            <span class="side"></span>
          {:else if confirmingId === m.id}
            <span class="side confirm">
              <span>Delete this memory from {channel}? There is no undo.</span>
              <button class="btn d" type="button" disabled={busy} onclick={() => remove(m.id)}>{busy ? 'Deleting…' : 'Delete'}</button>
              <button class="lnk" type="button" disabled={busy} onclick={() => (confirmingId = null)}>Cancel</button>
            </span>
          {:else}
            <span class="side">
              <button class="lnk" type="button" disabled={busy || editingId !== null} onclick={() => edit(m)}>Edit</button>
              <button class="lnk d" type="button" disabled={busy || editingId !== null} onclick={() => (confirmingId = m.id)}>Delete</button>
            </span>
          {/if}
        </div>
      {/each}
    {/if}
  </section>
</div>

<style>
  .page {
    display: grid;
    gap: 14px;
    min-width: 0;
  }
  .lane {
    display: grid;
    gap: 4px;
  }
  /* A memory body is prose and may carry newlines, paths and hashes: it
     wraps instead of the one-line ellipsis of a queue row. */
  .mem .ti {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    overflow: visible;
  }
  .mem .ti > .tag {
    margin-right: 8px;
    vertical-align: 1px;
  }
  .editor {
    display: grid;
    gap: 8px;
    margin-top: 2px;
  }
  .editor textarea {
    width: 100%;
    min-height: 64px;
    line-height: 1.5;
  }
  .edit-acts {
    display: flex;
    gap: 14px;
    align-items: center;
    flex-wrap: wrap;
  }
  .edit-acts .note {
    font: 12px var(--sans);
  }
  .side.confirm {
    white-space: normal;
    font: 12.5px var(--sans);
    color: var(--ink2);
    flex-wrap: wrap;
    justify-content: flex-end;
    max-width: 64ch;
  }
  .side.confirm > span {
    flex: 1 1 24ch;
    text-align: right;
  }
  @media (max-width: 700px) {
    .side.confirm {
      justify-content: flex-start;
    }
    .side.confirm > span {
      text-align: left;
      flex-basis: 100%;
    }
  }
</style>
