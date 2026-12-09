<script lang="ts">
  // Every card that waits on the operator, drawn one way (`lib/decision-card.ts`
  // builds the model): Home's queue row, the answers in three fixed slots on
  // the right (open · no · yes) so Allow and Publish sit at the same x down a
  // lane, any other answer on a line under them. `inline` is a session's own
  // list: the node is a chip, as the session's other rows show it.
  import { clock } from '../lib/clock.svelte'
  import { hasSlots, issueCard, permissionCard, questionCard, runAction, type CardAction, type DecisionModel } from '../lib/decision-card'
  import { formatAge } from '../lib/format'
  import { renderMessage } from '../lib/markdown'
  import { chipLabel } from '../lib/nodes'
  import { store } from '../lib/store.svelte'
  import type { OperatorIssue, OperatorQuestion, Permission } from '../lib/types'

  type Thread =
    | { kind: 'permission'; permission: Permission }
    | { kind: 'issue'; issue: OperatorIssue }
    | { kind: 'question'; question: OperatorQuestion }

  let { thread, inline = false, done }: { thread: Thread; inline?: boolean; done?: () => void } = $props()

  const ctx = $derived({ nodes: store.nodes, mesh: store.mesh, now: clock.now, self: store.node?.id ?? null })
  const m: DecisionModel = $derived(
    thread.kind === 'permission'
      ? permissionCard(thread.permission, ctx)
      : thread.kind === 'issue'
        ? issueCard(thread.issue, ctx)
        : questionCard(thread.question, ctx),
  )

  let busy = $state(false)
  let error = $state<string | null>(null)
  // A tap on an answer that cannot be given here says why under the card,
  // since a phone shows no title.
  let refused = $state<string | null>(null)
  let reply = $state('')
  let expanded = $state(false)
  let clamped = $state(false)
  let prompt = $state<HTMLElement | null>(null)

  $effect(() => {
    void m.reply?.prompt
    if (prompt && !expanded) clamped = prompt.scrollHeight > prompt.clientHeight + 1
  })

  async function act(a: CardAction | string, extra: { choice?: string; text?: string } = {}) {
    if (typeof a !== 'string' && a.disabled) {
      refused = a.reason ?? null
      return
    }
    const id = typeof a === 'string' ? a : a.id
    if (!id || busy) return
    busy = true
    error = null
    try {
      await runAction(m.source, id, extra)
      if (m.source.kind === 'permission') await store.refetch()
      else done?.()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }

  // The note goes with a picked choice, or alone as the answer: a choice such
  // as "Other" is worth little without the words that explain it.
  function answer(choice?: string) {
    const text = reply.trim()
    if (!choice && !text) return
    void act('answer', { choice, text })
  }
</script>

{#snippet action(a: CardAction | null)}
  {#if !a}
    <!-- empty: the slot keeps its place -->
  {:else if a.style === 'why'}
    <span class="why" title={a.title} data-testid={a.testid}>{a.label}</span>
  {:else if a.href}
    <a class="lnk" href={a.href} title={a.title} target={a.external ? '_blank' : undefined} rel={a.external ? 'noreferrer' : undefined}>{a.label}</a>
  {:else if a.style === 'btn p'}
    <button
      class="btn p"
      class:off={a.disabled}
      disabled={busy && !a.disabled}
      aria-disabled={a.disabled ? 'true' : undefined}
      title={a.reason ?? a.title}
      data-testid={a.testid}
      onclick={() => act(a)}>{a.label}</button
    >
  {:else}
    <button class={a.style} disabled={busy} title={a.title} data-testid={a.testid} onclick={() => act(a)}>{a.label}</button>
  {/if}
{/snippet}

<article class="qrow gutter decision tone-{m.tone}" class:inline data-testid={m.source.kind === 'issue' ? 'issue-draft-row' : m.source.kind === 'question' ? 'question-card' : 'permission-card'}>
  <span class="age">{formatAge(m.created_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{m.icon}</span>
  <div class="main">
    <div class="ti">
      <em>{m.label}</em>{#if m.titleHref}<a class="title" href={m.titleHref}>{m.title}</a>{:else}{m.title}{/if}
    </div>
    {#if m.meta.length}
      <div class="qrow-meta">
        {#each m.meta as part, i (i)}
          {#if inline && i === 0 && m.source.kind === 'permission'}
            <span class="chip" class:self={chipLabel(store.nodes, m.source.permission.node_id) === 'you'}>{chipLabel(store.nodes, m.source.permission.node_id)}</span>
          {:else if part.href}
            <a href={part.href}>{part.text}</a>
          {:else}
            <span>{#if part.icon}<span class="i">{part.icon}</span>{/if}{part.text}</span>
          {/if}
        {/each}
      </div>
    {/if}
    {#each m.notes as n, i (i)}
      <p class="cnote {n.kind}" title={n.title}>{n.text}{#if n.href}{' · '}<a href={n.href}>{n.link}</a>{/if}</p>
    {/each}
    {#if m.intent}
      <p class="cnote intent">
        {m.intent.text}{#if m.intent.session_id}{' · '}<a href="/sessions/{m.intent.session_id}">open the session</a
          >{#if m.intent.task_id}{' · '}<a href="/tasks/{m.intent.task_id}">the task</a>{/if}{' · '}<a href="/sessions/{m.intent.session_id}#authority"
            >why this is asked</a
          >{/if}
      </p>
    {/if}
    {#if m.reply}
      <!-- An agent's words, rendered as its messages in the log are: Markdown,
           with nothing fetched and embedded HTML escaped. -->
      <div class="prompt md" class:clamp={!expanded} bind:this={prompt}>{@html renderMessage(m.reply.prompt)}</div>
      {#if clamped || expanded}
        <button class="lnk more" type="button" aria-expanded={expanded} onclick={() => (expanded = !expanded)}>{expanded ? 'show less' : 'show all'}</button>
      {/if}
      <!-- The note comes first, so it is there to fill before a choice sends it. -->
      <form
        class="reply"
        class:choosing={m.reply.choices.length > 0}
        onsubmit={(e) => {
          e.preventDefault()
          answer()
        }}
      >
        <input
          class="input"
          bind:value={reply}
          placeholder={m.reply.choices.length ? 'Optional note, sent with a choice or on its own' : 'Free-text answer'}
          aria-label={m.reply.choices.length ? 'Note' : 'Answer'}
          disabled={busy || m.reply.answerHeld !== null}
        />
        {#each m.reply.choices as choice (choice)}
          <button type="button" class="btn" onclick={() => answer(choice)} disabled={busy || m.reply.answerHeld !== null}>{choice}</button>
        {/each}
        <button class="btn" class:p={!m.reply.choices.length} type="submit" disabled={busy || m.reply.answerHeld !== null || !reply.trim()}>
          {m.reply.choices.length ? 'Send note only' : 'Answer'}
        </button>
        <button type="button" class="lnk d cancel" onclick={() => act('cancel')} disabled={busy || m.reply.cancelHeld !== null} title={m.reply.cancelHeld ?? undefined}
          >Cancel question</button
        >
      </form>
    {/if}
    {#if m.request}
      <details class="request">
        <summary>Full request</summary>
        <pre>{m.request}</pre>
      </details>
    {/if}
    {#if refused}<p class="cnote refused" role="status">{refused}</p>{/if}
    {#if error}<p class="cnote err" role="alert">{error}</p>{/if}
  </div>
  {#if hasSlots(m) || m.extras.length || m.why}
    <div class="side">
      <div class="slots">
        <span class="slot">{@render action(m.slots.open)}</span>
        <span class="slot">{@render action(m.slots.no)}</span>
        <span class="slot">{@render action(m.slots.yes)}</span>
        {#if m.extras.length || m.why}
          <div class="extra">
            {#if m.why}<span class="why" title={m.why.title}>{m.why.text}</span>{/if}
            {#each m.extras as a, i (i)}{@render action(a)}{/each}
          </div>
        {/if}
      </div>
    </div>
  {:else if m.reply && m.why}
    <div class="side"><span class="why" title={m.why.title}>{m.why.text}</span></div>
  {/if}
</article>

<style>
  .decision .main {
    min-width: 0;
  }
  .decision .title {
    color: inherit;
    text-decoration: none;
    font-weight: 500;
  }
  .decision .title:hover {
    text-decoration: underline;
  }
  .decision .ti {
    font-weight: 500;
  }
  .decision .ti > em {
    font-weight: 400;
  }
  .decision .i {
    margin-right: 4px;
  }
  .cnote {
    margin: 3px 0 0;
    font: 11.5px var(--mono);
    color: var(--dim);
    overflow-wrap: anywhere;
  }
  .cnote a {
    color: var(--acc);
  }
  /* Possibly decided on a node whose frames arrive late: a fact, not an ask. */
  .cnote.stale {
    color: var(--ink2);
  }
  .cnote.err {
    color: var(--crit);
  }
  .cnote.refused {
    color: var(--ink2);
  }
  .why {
    font: 11.5px var(--mono);
    color: var(--dim);
    white-space: normal;
  }
  /* Shown, not given: Allow that only the item's page can give. */
  .slot .off {
    opacity: 0.4;
    cursor: not-allowed;
  }
  .request {
    min-width: 0;
    margin-top: 6px;
    color: var(--dim);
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
    font: 12px var(--mono);
  }
  /* A question's prompt: three lines, then "show all" in place. */
  .prompt {
    margin: 6px 0 4px;
    overflow-wrap: anywhere;
    font-size: 14px;
    line-height: 20px;
  }
  .prompt.clamp {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    overflow: hidden;
  }
  .more {
    font-size: 12.5px;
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
  .md :global(code) {
    background: var(--s2);
    border-radius: 3px;
    padding: 0 3px;
    font: 12.5px var(--mono);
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
  }
  .md :global(blockquote) {
    border-left: 2px solid var(--rule);
    padding-left: 1.5ch;
    color: var(--ink2);
  }
  .reply {
    display: flex;
    gap: 8px 12px;
    flex-wrap: wrap;
    align-items: center;
    margin-top: 8px;
  }
  .reply .input {
    flex: 1 1 12rem;
    background-color: var(--s2);
  }
  /* With choices, the note takes its own line above them. */
  .reply.choosing .input {
    flex-basis: 100%;
  }
  /* Withdrawing ends the reply row. */
  .reply .cancel {
    margin-left: auto;
  }
  .decision .qrow-meta .chip {
    vertical-align: baseline;
  }
</style>
