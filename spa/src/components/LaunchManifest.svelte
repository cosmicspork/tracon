<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  // What a channel's sessions launch with, beyond what the node decides for
  // them: the operator's standing notes, skills and agents.
  //
  // The pane shows two things on purpose. The *selection* is what is imported
  // now; the *manifest* is the revision and digest a launch would build from
  // it. They are not the same fact — a running session holds the revision it
  // staged, and nothing here reaches it — so saying "applies at the next
  // launch" is the honest thing to put in front of an operator.
  //
  // Notes are edited here rather than only over the API because they are the
  // one part of a session's orientation the node does not write for itself:
  // everything else it is told is tracon's account of the installation, and a
  // standing note is the operator's own. Something that reaches every session
  // on a channel needs a place the operator can find it and read it back.
  import { api } from '../lib/api'
  import { shortHash } from '../lib/names'
  import Name from './Name.svelte'
  import { autogrow } from '../lib/autogrow'
  import { store } from '../lib/store.svelte'
  import type { ManifestView } from '../lib/types'

  const INSTRUCTION = 'instruction'

  /** The channel Settings' switcher picked; without one, this card picks its own. */
  let { channel: given = '' }: { channel?: string } = $props()
  let channel = $state('')
  let view = $state<ManifestView | null>(null)
  let source = $state('')
  let noteName = $state('')
  let noteBody = $state('')
  let busy = $state('')
  let error = $state('')
  // A refused action, shown beside the control that asked: `on` is
  // 'import', 'note', or the removed item's kind and name.
  let failed = $state<{ on: string; message: string } | null>(null)
  let note = $state('')
  let warnings = $state<string[]>([])

  const local = $derived(store.node?.loopback ?? false)
  const channels = $derived(store.channels.filter((c) => !c.archived))
  const current = $derived(given || channel || channels[0]?.name || 'personal')

  async function load(name: string) {
    try {
      view = await api.manifest(name)
      error = ''
    } catch (e) {
      view = null
      error = e instanceof Error ? e.message : String(e)
    }
  }

  // One read per channel the operator selects, not an effect on every keystroke.
  $effect(() => {
    void load(current)
  })

  async function act(what: string, f: () => Promise<unknown>, on = what) {
    busy = what
    failed = null
    note = ''
    try {
      await f()
    } catch (e) {
      failed = { on, message: e instanceof Error ? e.message : String(e) }
    } finally {
      busy = ''
      await load(current)
    }
  }

  const importSkill = () =>
    act('import', async () => {
      const result = await api.importSkill(current, source.trim())
      warnings = result.warnings
      note = `${result.name} imported — ${result.files.length} file(s). Applies at the next launch.`
      source = ''
    })

  const remove = (kind: string, name: string) =>
    act('remove', async () => {
      await api.removeManifestItem(current, kind, name)
      warnings = []
      note = `${name} removed. Running sessions keep the manifest they launched with.`
    }, `${kind}:${name}`)

  const notes = $derived(view?.items.filter((i) => i.kind === INSTRUCTION) ?? [])
  const installed = $derived(view?.items.filter((i) => i.kind !== INSTRUCTION) ?? [])

  // Saving under an existing name replaces that note, which is also how one is
  // edited: the store keys a manifest item by (channel, kind, name).
  const saveNote = () =>
    act('note', async () => {
      const name = noteName.trim()
      await api.putManifestText(current, INSTRUCTION, name, noteBody)
      note = `${name} saved. Sessions already running keep the notes they launched with.`
      noteName = ''
      noteBody = ''
    })

  function editNote(name: string, body: string) {
    noteName = name
    noteBody = body
  }
</script>

<Card title="Skills and instructions" note="Operator notes, skills and agents a channel's sessions launch with. Changes apply at the next launch.">

  {#if !given}
    <label class="picker">
      <span>Channel</span>
      <select value={current} onchange={(event) => (channel = event.currentTarget.value)}>
        {#each channels as c (c.name)}<option value={c.name}>{c.name}</option>{/each}
      </select>
    </label>
  {/if}

  {#if view}
    <div class="rev">
      {#if view.next}
        <span class="chip">next launch r{view.next.revision}</span>
        <span class="mono"><Name kind="manifest" id={view.next.digest} channel={current} renamable /></span>
      {:else}
        <span class="chip bad">will not build</span>
      {/if}
      {#if view.recorded}
        <span class="mono dim">last recorded r{view.recorded.revision}</span>
      {/if}
    </div>

    {#if view.error}
      <p class="why"><b>This manifest would be refused at launch</b><i>{view.error}</i></p>
    {/if}

    {#if installed.length}
      <div class="items">
        {#each installed as item (item.kind + item.name)}
          <div class="item">
            <span class="chip">{item.kind}</span>
            <span class="name">{item.name}</span>
            <span class="mono dim">{item.source}</span>
            {#if item.digest}<span class="mono dim"><Name id={item.digest} label={shortHash(item.digest)} /></span>{/if}
            <button
              class="btn"
              disabled={busy !== ''}
              onclick={() => remove(item.kind, item.name)}>Remove</button
            >
            {#each item.warnings as w (w)}<small class="warn">{w}</small>{/each}
            {#if failed?.on === `${item.kind}:${item.name}`}<small class="bad" role="alert">{failed.message}</small>{/if}
          </div>
        {/each}
      </div>
    {:else}
      <div class="empty">
        No skills or agents.
      </div>
    {/if}

    <div class="notes">
      <h4>Operator notes</h4>
      <small>Every session on this channel reads these. Same name replaces.</small>
      {#each notes as n (n.name)}
        <div class="note-row">
          <span class="name">{n.name}</span>
          <button class="btn" disabled={busy !== ''} onclick={() => editNote(n.name, n.body)}
            >Edit</button
          >
          <button class="btn" disabled={busy !== ''} onclick={() => remove(n.kind, n.name)}
            >Remove</button
          >
          <p class="body">{n.body}</p>
          {#if failed?.on === `${n.kind}:${n.name}`}<small class="bad" role="alert">{failed.message}</small>{/if}
        </div>
      {/each}
      <label>
        <span>Name</span>
        <input bind:value={noteName} spellcheck="false" placeholder="house-style" />
      </label>
      <label>
        <span>Note</span>
        <textarea
          class="grow"
          bind:value={noteBody}
          use:autogrow={noteBody}
          rows="4"
          placeholder="Prefer small commits. Ask before adding a dependency."
        ></textarea>
      </label>
      <div class="acts">
        <button
          class="btn p"
          disabled={busy !== '' || noteName.trim() === '' || noteBody.trim() === ''}
          onclick={saveNote}>{busy === 'note' ? 'Saving…' : 'Save note'}</button
        >
        {#if failed?.on === 'note'}<small class="bad" role="alert">{failed.message}</small>{/if}
      </div>
    </div>

    <label>
      <span>Import a skill</span>
      <input
        bind:value={source}
        disabled={!local}
        spellcheck="false"
        placeholder="/path/to/skill-package, or /path#git-rev"
      />
      <small>A directory with a SKILL.md on the node's machine. No URLs. Its scripts run as code.</small>
    </label>
    <div class="acts">
      <button
        class="btn p"
        disabled={!local || busy !== '' || source.trim() === ''}
        onclick={importSkill}>{busy === 'import' ? 'Importing…' : 'Import'}</button
      >
      {#if note}<small>{note}</small>{/if}
      {#if failed?.on === 'import'}<small class="bad" role="alert">{failed.message}</small>{/if}
    </div>
    {#each warnings as w (w)}<small class="warn">{w}</small>{/each}

  {:else if error}
    <p class="why"><b>The manifest could not be read</b><i>{error}</i></p>
  {:else}
    <div class="empty">Reading the manifest…</div>
  {/if}
</Card>

<style>
  label {
    display: grid;
    gap: 5px;
    min-width: 0;
    max-width: 560px;
  }
  .picker {
    max-width: 320px;
  }
  label > span {
    font: 500 11px var(--mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--ink2);
  }
  input,
  select,
  textarea {
    background: var(--s2);
    border: 0;
    border-radius: 4px;
    color: var(--ink);
    padding: 8px 10px;
    font: 13.5px var(--sans);
    min-width: 0;
  }
  .notes {
    display: grid;
    gap: 8px;
    max-width: 560px;
    min-width: 0;
  }
  .notes h4 {
    margin: 0;
    font: 500 11px var(--mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--ink2);
  }
  .note-row {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
    padding: 6px 0;
    border-top: 1px solid var(--rule);
  }
  .note-row .body {
    flex-basis: 100%;
    margin: 0;
    white-space: pre-wrap;
    font: 12.5px var(--sans);
    color: var(--dim);
  }
  .rev,
  .acts {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .items {
    display: grid;
    gap: 6px;
  }
  .item {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
    padding: 6px 0;
    border-top: 1px solid var(--rule);
  }
  .name {
    font: 500 13px var(--sans);
    color: var(--ink);
  }
  .mono {
    font: 12px var(--mono);
    color: var(--ink2);
  }
  small {
    font-size: 12.5px;
    color: var(--dim);
  }
  .warn {
    flex-basis: 100%;
    color: var(--wait);
  }
  .bad {
    flex-basis: 100%;
    color: var(--crit);
  }
  .dim {
    color: var(--dim);
    font-size: 12.5px;
  }
  .why {
    margin: 0;
    font: 12.5px var(--mono);
    color: var(--crit);
    display: grid;
    gap: 4px;
  }
</style>
