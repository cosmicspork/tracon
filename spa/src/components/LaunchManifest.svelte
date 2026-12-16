<script lang="ts">
  import { ICON } from '../lib/icons'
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
    <label class="field channel-pick">
      <span>Channel</span>
      <select class="select" value={current} onchange={(event) => (channel = event.currentTarget.value)}>
        {#each channels as c (c.name)}<option value={c.name}>{c.name}</option>{/each}
      </select>
    </label>
  {/if}

  {#if view}
    <div class="qrow-meta rev">
      {#if view.next}
        <span class="chip">next launch r{view.next.revision}</span>
        <span><Name kind="manifest" id={view.next.digest} channel={current} renamable /></span>
      {:else}
        <span class="chip bad">will not build</span>
      {/if}
      {#if view.recorded}
        <span>last recorded r{view.recorded.revision}</span>
      {/if}
    </div>

    {#if view.error}
      <p class="why"><b>This manifest would be refused at launch</b><i>{view.error}</i></p>
    {/if}

    {#if installed.length}
      <div class="srows items">
        {#each installed as item (item.kind + item.name)}
          <div class="srow item">
            <div class="grow">
              <div class="nm"><span class="tag">{item.kind}</span>{item.name}</div>
              <div class="qrow-meta">
                <span><code>{item.source}</code></span>
                {#if item.digest}<span><Name id={item.digest} label={shortHash(item.digest)} /></span>{/if}
              </div>
              {#each item.warnings as w (w)}<div class="body note"><span class="gl" aria-hidden="true">{ICON.warning}</span>{w}</div>{/each}
              {#if failed?.on === `${item.kind}:${item.name}`}<div class="body note crit" role="alert">{failed.message}</div>{/if}
            </div>
            <div class="ra">
              <button class="lnk d" disabled={busy !== ''} onclick={() => remove(item.kind, item.name)}>Remove</button>
            </div>
          </div>
        {/each}
      </div>
    {:else}
      <div class="empty">No skills or agents.</div>
    {/if}

    <div class="sub">
      <p class="lbl-caps">Operator notes</p>
      <small class="note">Every session on this channel reads these. Same name replaces.</small>
      {#if notes.length}
        <div class="srows">
          {#each notes as n (n.name)}
            <div class="srow note-row">
              <div class="grow">
                <div class="nm">{n.name}</div>
                <div class="body">{n.body}</div>
                {#if failed?.on === `${n.kind}:${n.name}`}<div class="body note crit" role="alert">{failed.message}</div>{/if}
              </div>
              <div class="ra">
                <button class="lnk" disabled={busy !== ''} onclick={() => editNote(n.name, n.body)}>Edit</button>
                <button class="lnk d" disabled={busy !== ''} onclick={() => remove(n.kind, n.name)}>Remove</button>
              </div>
            </div>
          {/each}
        </div>
      {/if}
      <div class="fgrid three">
        <label class="field">
          <span>Name</span>
          <input class="input mono" bind:value={noteName} spellcheck="false" placeholder="house-style" />
        </label>
        <label class="field s2">
          <span>Note</span>
          <textarea
            class="input grow"
            bind:value={noteBody}
            use:autogrow={noteBody}
            rows="4"
            placeholder="Prefer small commits. Ask before adding a dependency."
          ></textarea>
        </label>
      </div>
      <div class="form-acts">
        <button
          class="btn"
          disabled={busy !== '' || noteName.trim() === '' || noteBody.trim() === ''}
          onclick={saveNote}>{busy === 'note' ? 'Saving…' : 'Save note'}</button
        >
        {#if failed?.on === 'note'}<small class="note crit" role="alert">{failed.message}</small>{/if}
      </div>
    </div>

    <div class="sub">
      <div class="fgrid">
        <label class="field s3">
          <span>Import a skill</span>
          <input
            class="input mono"
            bind:value={source}
            disabled={!local}
            spellcheck="false"
            placeholder="/path/to/skill-package, or /path#git-rev"
          />
          <small>A directory with a SKILL.md on the node's machine. No URLs. Its scripts run as code.</small>
        </label>
      </div>
      <div class="form-acts">
        <button
          class="btn"
          disabled={!local || busy !== '' || source.trim() === ''}
          onclick={importSkill}>{busy === 'import' ? 'Importing…' : 'Import'}</button
        >
        {#if note}<small class="note">{note}</small>{/if}
        {#if failed?.on === 'import'}<small class="note crit" role="alert">{failed.message}</small>{/if}
      </div>
      {#each warnings as w (w)}<small class="note"><span class="gl" aria-hidden="true">{ICON.warning}</span>{w}</small>{/each}
    </div>

  {:else if error}
    <p class="why"><b>The manifest could not be read</b><i>{error}</i></p>
  {:else}
    <div class="empty">Reading the manifest…</div>
  {/if}
</Card>

<style>
  .channel-pick {
    max-width: 320px;
  }
  .rev {
    margin-top: 0;
  }
  .note-row .body {
    white-space: pre-wrap;
  }
  .gl {
    font-family: var(--mono);
    margin-right: 6px;
  }
  .why {
    margin: 0;
    font: 13px var(--sans);
    color: var(--crit);
    display: grid;
    gap: 4px;
  }
</style>
