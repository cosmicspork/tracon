<script lang="ts">
  import { api } from '../lib/api'
  import { intentLabel } from '../lib/attention'
  import { autogrow } from '../lib/autogrow'
  import { clock } from '../lib/clock.svelte'
  import { formatAge, formatExpiry } from '../lib/format'
  import { chipLabel, HELD_TITLE, nodeById, nodeLabel, STALE_TITLE, staleReason, unreachableReason } from '../lib/nodes'
  import { argumentsHash, cardRequest, editableFields, editedArguments, isApproval, isEgress, isWarmUpEgress, peerAdminCard, peerPreviewFirst, policyNote, policyNoteLine, withheldOptions } from '../lib/permission'
  import { permissionOptions, type Permission } from '../lib/types'
  import { store } from '../lib/store.svelte'
  import { ICON } from '../lib/icons'

  let { permission, inline = false }: { permission: Permission; inline?: boolean } = $props()

  let busy = $state(false)
  let error = $state<string | null>(null)
  let drafts = $state<Record<string, string>>({})

  let notes = $state('')
  let composing = $state(false)

  const owner = $derived(nodeById(store.nodes, permission.node_id))
  // A card another node holds is decided there: an answer here is relayed.
  // Allowing one that is an admin action there is confirmed here, with this
  // node's passkey for that node, unless the owner is not known here. The
  // Home lane asks the same question, so the two never disagree.
  const peer = $derived(!owner?.is_self)
  const withheld = $derived(withheldOptions(store.nodes, permission))
  const adminOnPeer = $derived(peerAdminCard(store.nodes, permission))
  // A peer's held plugin call is allowed on its page, once the preview is read.
  const previewFirst = $derived(peerPreviewFirst(store.nodes, permission))
  const options = $derived(permissionOptions(permission).filter((o) => !withheld.includes(o.option_id)))
  // Allowing it is the owner's to confirm; turning it down is still yours.
  const allowElsewhere = $derived(withheld.includes('allow_once'))
  // A host a session asked to reach: its answers say how long it stays open,
  // and there is nothing in it to edit.
  const egress = $derived(isEgress(permission))
  const warmUp = $derived(isWarmUpEgress(permission))
  // A held call is read and edited on its own page, a known peer's too (read
  // from its owner); only one whose owner is not known here has no page.
  const noPage = $derived(!owner)
  const fields = $derived(egress || allowElsewhere ? [] : editableFields(permission, noPage))
  const held = $derived(unreachableReason(store.nodes, store.mesh, permission.node_id))
  // Its node's frames reach this one minutes late: it may be decided there.
  const stale = $derived(held === null ? staleReason(store.nodes, permission.node_id) : null)
  // What the session was started to do. Answering "may I run this" without it
  // means opening the session to find out, which is most of the interruption.
  const intent = $derived(intentLabel(permission))
  // An unanswered request is denied when it expires: that is the contract the
  // node keeps, and once it has lapsed there is no decision left to offer.
  // Leaving the buttons live would let a deferral be recorded as consent.
  const lapsed = $derived(permission.expires_ms <= clock.now)
  // A brokered call held for you rather than a harness waiting on you: the
  // node runs it when you allow it, and the caller reads the outcome later.
  const approval = $derived(isApproval(permission))
  // A setup proposal its session raised: allowing it can restart the session.
  const restartable = $derived(options.some((o) => o.kind === 'allow_restart'))
  // A held call is read and edited on its own page; its card names it.
  const request = $derived(cardRequest(permission, noPage))
  // Asked only because the running policy is older than the build's.
  const note = $derived(policyNote(permission))
  const noteTool = $derived.by(() => {
    try {
      return String(JSON.parse(permission.raw_input ?? 'null')?.tool ?? permission.title)
    } catch {
      return permission.title
    }
  })
  const command = $derived.by(() => {
    try {
      const input = JSON.parse(permission.raw_input ?? 'null')
      return typeof input?.command === 'string' ? input.command : null
    } catch {
      return null
    }
  })

  async function answer(optionId: string) {
    busy = true
    error = null
    try {
      // Saving a fetch card's pattern runs the fetch as allowing it once
      // does, with the pattern as edited here.
      const runs = optionId === 'allow_once' || optionId === 'allow_channel' || optionId === 'allow_restart'
      const edited = runs && !egress ? editedArguments(permission, drafts) : undefined
      // A peer's approval has no page here to ask for changes on, so the
      // notes are written on the card.
      const said = optionId === 'request_changes' ? { notes: notes.trim() } : {}
      await api.answer(permission.id, optionId, edited, { ...said, argumentsHash: argumentsHash(permission) })
      await store.refetch()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }

  function label(kind: string, name: string): string {
    // A harness's own "always" is never offered: it would widen the harness's
    // standing rules, which are the node's. The node's session grant is
    // offered instead, and its name says exactly how wide it is.
    // A fetch card's answers say what each does: once, saved, denied.
    if (egress || options.some((o) => o.kind === 'allow_channel')) return name
    return { allow_once: 'Allow', reject_once: 'Deny' }[kind] ?? name
  }
</script>

<div class="perm {inline ? '' : held !== null || lapsed || stale !== null ? 'tone-dim' : 'tone-wait'}" class:inline class:held={held !== null || lapsed}>
  <span class="bar"></span>
  {#if !inline}
    <span class="mono head">{formatAge(permission.created_ms, clock.now)}</span>
    <span class="gi" aria-hidden="true">{egress ? ICON.fetch : ICON.ask}</span>
  {/if}
  <span class="t">
    <em>{approval ? 'Approval' : 'Permission'}</em>
    {permission.title}
    <small
      >{#if inline}<span class="chip" class:self={owner?.is_self} class:off={held !== null}>{chipLabel(store.nodes, permission.node_id)}</span>{:else}<span
          class="i">{ICON.runner}</span>{nodeLabel(store.nodes, permission.node_id)}{/if} · {permission.kind ?? 'tool'} · {lapsed
        ? approval
          ? 'expired · nothing ran'
          : 'expired · denied by default'
        : formatExpiry(permission.expires_ms, clock.now)}{warmUp && !lapsed
        ? ' · the warm-up was refused; saving the host warms it again'
        : egress && !lapsed
        ? ' · the session was refused and retries once you answer'
        : restartable && !lapsed
          ? ' · Allow leaves the session in its old sandbox; restarting carries it on in the new setup'
        : approval && !lapsed
          ? ' · nothing is waiting; allowing it runs the call'
          : ''}{command &&
      command !== permission.title
        ? ` · ${command}`
        : ''}</small
    >
    {#if stale}<small class="stale" title={STALE_TITLE}>{stale}</small>{/if}
    {#if error}<small class="err" role="alert">{error}</small>{/if}
    {#if note}
      <small class="policy-note"
        >{policyNoteLine(note, noteTool)} · {#if note.signs_here}<a href="/settings#everywhere">apply it in Settings › Policy</a
          >{:else if note.key_holders.length}sign it on {note.key_holders.join(' or ')}{:else}sign it where the operator key is{/if}</small
      >
    {/if}
    {#if permission.session_id}
      <small class="intent"
        >{intent} · <a href="/sessions/{permission.session_id}">open the session</a
        >{#if permission.intent?.work_item_id}{' · '}<a href="/tasks/{permission.intent.work_item_id}">the task</a>{/if} ·
        <a href="/sessions/{permission.session_id}#authority">why this is asked</a></small
      >
    {:else}
      <small class="intent">{intent}</small>
    {/if}
  </span>
  <span class="act">
    {#if approval && owner}
      <!-- A peer's is read from it there, its plugin's preview with it. -->
      <a class="lnk" href="/approvals/{permission.id}" title={peer ? `Read it, with its preview, from ${nodeLabel(store.nodes, permission.node_id)}, and decide it` : 'Read, edit, and decide it on its own page'}>Open</a>
    {/if}
    {#if held !== null}
      <span class="why" title={HELD_TITLE}>{held}</span>
    {:else if lapsed}
      <span class="why"
        >{approval ? 'expired unanswered · nothing ran' : 'denied by default'}</span
      >
    {:else}
      {#each options.filter((o) => o.kind === 'reject_once') as o (o.option_id)}
        <button class="lnk d" disabled={busy} onclick={() => answer(o.option_id)}
          >{label(o.kind, o.name)}</button
        >
      {/each}
      {#if peer && approval}
        {#each options.filter((o) => o.kind === 'request_changes') as o (o.option_id)}
          <button class="lnk" disabled={busy} aria-expanded={composing} onclick={() => (composing = !composing)}
            >{o.name}…</button
          >
        {/each}
      {/if}
      {#each options.filter((o) => o.kind === 'allow_repo') as o (o.option_id)}
        <button class="lnk" disabled={busy} title={warmUp ? "Adds it to the repository's egress and warms the cache again" : "Also adds it to the repository's egress for later sessions"} onclick={() => answer(o.option_id)}
          >{label(o.kind, o.name)}</button
        >
      {/each}
      {#each options.filter((o) => o.kind === 'allow_channel') as o (o.option_id)}
        <button class="lnk" disabled={busy} title="Adds the pattern to this channel's fetch allow list, then fetches; a signed denial still wins" onclick={() => answer(o.option_id)}
          >{o.name}</button
        >
      {/each}
      {#each options.filter((o) => o.kind === 'allow_session') as o (o.option_id)}
        <button class="lnk" disabled={busy} title={egress ? 'Opens the host until this session ends' : 'Recorded on the session; a signed denial still wins'} onclick={() => answer(o.option_id)}
          >{label(o.kind, o.name)}</button
        >
      {/each}
      {#each options.filter((o) => o.kind === 'allow_restart') as o (o.option_id)}
        <button class="lnk" disabled={busy} title="Writes the entry, rebuilds the repository's image and preparation, then carries the session on in the new setup, uncommitted files kept" onclick={() => answer(o.option_id)}
          >{o.name}</button
        >
      {/each}
      {#each options.filter((o) => o.kind === 'allow_once' && !previewFirst) as o (o.option_id)}
        <button class="btn p" disabled={busy} title={restartable ? 'Writes the entry; the running session keeps its old sandbox' : undefined} onclick={() => answer(o.option_id)}
          >{label(o.kind, o.name)}</button
        >
      {/each}
      {#if previewFirst}
        <span class="why" data-testid="preview-first">open it to allow: its preview is read from {nodeLabel(store.nodes, permission.node_id)}</span>
      {/if}
      {#if adminOnPeer}
        <span
          class="why"
          data-testid="admin-on-peer"
          title={`Allowing it asks for your passkey. ${nodeLabel(store.nodes, permission.node_id)} takes it only with the operator's word, signed by the operator key here or at the mesh's home.`}
          >admin action on {nodeLabel(store.nodes, permission.node_id)}</span
        >
      {/if}
      {#if allowElsewhere}
        <span class="why" data-testid="decide-on-owner" title="Confirmed with that node's passkey"
          >allow on {nodeLabel(store.nodes, permission.node_id)}</span
        >
      {/if}
    {/if}
  </span>
  {#if composing && held === null && !lapsed}
    <div class="fields">
      <label>
        <span>what to change</span>
        <textarea class="grow" bind:value={notes} use:autogrow={notes} disabled={busy} spellcheck="true"></textarea>
      </label>
      <div class="act">
        <button class="btn" disabled={busy || !notes.trim()} onclick={() => answer('request_changes')}>Request changes</button>
      </div>
    </div>
  {/if}
  {#if fields.length && held === null && !lapsed}
    <div class="fields">
      {#each fields as f (f.key)}
        <label>
          <span>{f.key}</span>
          <textarea
            class="grow"
            value={f.value}
            use:autogrow={f.value}
            disabled={busy}
            spellcheck="true"
            oninput={(e) => (drafts[f.key] = e.currentTarget.value)}
          ></textarea>
        </label>
      {/each}
    </div>
  {/if}
  {#if request}
    <details class="request">
      <summary>Full request</summary>
      <pre>{request}</pre>
    </details>
  {/if}
</div>

<style>
  /* On Home: the transcript's gutter (age | icon | request | answers), the
     state a 3px bar plus wash. Inline in a session it keeps its own bar. */
  .perm:not(.inline) {
    grid-template-columns: 52px 22px minmax(0, 1fr) auto;
    column-gap: 10px;
    align-items: start;
    padding: 10px 14px;
    border-radius: 0 6px 6px 0;
  }
  .perm:not(.inline) > .bar {
    display: none;
  }
  .perm:not(.inline) > .head {
    font-size: 12px;
    padding-top: 2px;
  }
  .perm:not(.inline) > .act {
    align-self: center;
  }
  .gi {
    font: 14px/20px var(--mono);
    text-align: center;
    color: var(--wait);
  }
  .i {
    margin-right: 4px;
  }
  .perm.held .gi {
    color: var(--dim);
  }
  .perm {
    display: grid;
    grid-template-columns: 3px 72px minmax(0, 1fr) auto;
    gap: 0 14px;
    align-items: center;
    border-radius: 4px;
    padding: 10px 14px 10px 0;
    overflow: hidden;
  }
  /* Inline in a session: its own bar column and wash. On Home the row's
     tone class draws them. */
  .perm.inline {
    background: linear-gradient(90deg, var(--wash-wait), var(--s1) 42%);
  }
  .perm.inline {
    grid-template-columns: 3px minmax(0, 1fr) auto;
    border-radius: 0 4px 4px 0;
  }
  .request {
    grid-column: 3 / -1;
    min-width: 0;
    margin-top: 6px;
    color: var(--dim);
  }
  .inline .request {
    grid-column: 2 / -1;
  }
  .fields {
    grid-column: 3 / -1;
    display: grid;
    gap: 8px;
    margin-top: 8px;
    min-width: 0;
  }
  .inline .fields {
    grid-column: 2 / -1;
  }
  .fields label {
    display: grid;
    gap: 3px;
  }
  .fields span {
    font: 11px var(--mono);
    color: var(--dim);
  }
  .fields textarea {
    width: 100%;
    box-sizing: border-box;
    font: 12.5px/1.45 var(--mono);
    color: var(--ink);
    background: var(--bg);
    border: 1px solid transparent;
    border-radius: 3px;
    padding: 8px;
  }
  .fields textarea:focus {
    outline: none;
    border-color: var(--wait);
  }
  .request summary {
    cursor: pointer;
    font: 11px var(--mono);
  }
  .request pre {
    max-height: 280px;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--ink);
    background: var(--bg);
    padding: 8px;
    border-radius: 3px;
  }
  .bar {
    /* Down every row the card grows into, not just the first: the rows below
       are empty unless the request has fields or a body, and rows have no gap. */
    grid-row: 1 / span 4;
    align-self: stretch;
    background: var(--wait);
    border-radius: 2px 0 0 2px;
  }
  .head {
    color: var(--dim);
  }
  .t {
    font-weight: 500;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .t em {
    font-style: normal;
    font-weight: 400;
    color: var(--wait);
  }
  .t small {
    display: block;
    font: 12px var(--mono);
    color: var(--dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    margin-top: 2px;
  }
  /* What the session is for, and the way into it. A request answered without
     this is answered blind. */
  .t small.intent {
    font-size: 11.5px;
  }
  .t small.intent a {
    color: var(--acc);
  }
  .t small.policy-note {
    font-size: 11.5px;
    white-space: normal;
  }
  .t small.policy-note a {
    color: var(--acc);
  }
  /* Possibly decided on a node whose frames arrive late: a fact, not an ask. */
  .t small.stale {
    color: var(--ink2);
    white-space: normal;
  }
  .t small.err {
    color: var(--crit);
    white-space: normal;
  }
  .act {
    display: flex;
    gap: 12px;
    align-items: center;
    white-space: nowrap;
  }
  .why {
    font: 11.5px var(--mono);
    color: var(--dim);
  }
  /* Held: the owner cannot be reached, so nothing here is on you yet. */
  .perm.inline.held {
    background: linear-gradient(90deg, var(--wash-dim), var(--s1) 42%);
  }
  .perm.held .bar {
    background: var(--dim);
  }
  .perm.held .t em {
    color: var(--dim);
  }
  .t small .chip {
    vertical-align: baseline;
  }
  /* A phone has no room for the title beside up to four answers: the answers
     take their own row and wrap. */
  @media (max-width: 700px) {
    .perm.inline {
      grid-template-columns: 3px minmax(0, 1fr);
    }
    .perm:not(.inline) {
      grid-template-columns: 40px 18px minmax(0, 1fr);
      padding: 10px;
    }
    .inline .head {
      display: none;
    }
    .perm:not(.inline) .act {
      grid-column: 3;
    }
    .perm:not(.inline) .request,
    .perm:not(.inline) .fields {
      grid-column: 3 / -1;
    }
    /* Wrapped, not cut: the expiry, an answer's error and the links into the
       session are all past where one line ends on a phone. */
    .t,
    .t small {
      white-space: normal;
      overflow-wrap: anywhere;
    }
    .act {
      grid-column: 2;
      flex-wrap: wrap;
      gap: 6px 16px;
      margin-top: 8px;
      white-space: normal;
    }
    .request,
    .fields,
    .inline .request,
    .inline .fields {
      grid-column: 2 / -1;
    }
  }
</style>
