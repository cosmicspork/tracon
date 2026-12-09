<script lang="ts">
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { renderMessage } from '../lib/markdown'
  import { store } from '../lib/store.svelte'
  import { cannotReach, HELD_TITLE, nodeLabel, STALE_TITLE, staleReason } from '../lib/nodes'
  import type { OperatorQuestion } from '../lib/types'

  let { question, done }: { question: OperatorQuestion; done?: () => void } = $props()
  let answer = $state('')
  let busy = $state(false)
  let error = $state<string | null>(null)
  const choices = $derived.by(() => {
    try { return JSON.parse(question.choices_json) as string[] } catch { return [] }
  })
  // A question mirrored here is answered here, and the node that asked it
  // releases its session. One read from a peer's own list (`held_by`) is
  // answered on that peer, and any question is withdrawn where it was
  // asked; both with the operator's word when that is a peer (#1299).
  const own = $derived(question.node_id === store.node?.id)
  const askedOn = $derived(own ? '' : question.node_id)
  // An answer to a mirrored question is kept here until its node returns;
  // one held by a peer, and any withdrawal elsewhere, needs that node now.
  const answerHeld = $derived(cannotReach(store.nodes, store.mesh, question.held_by))
  const cancelHeld = $derived(cannotReach(store.nodes, store.mesh, askedOn))
  // Its node's frames reach this one minutes late: it may be answered there.
  const stale = $derived(answerHeld === null ? staleReason(store.nodes, question.held_by ?? askedOn) : null)
  // The note goes with a picked choice, or alone as the answer: a choice
  // such as "Other" is worth little without the words that explain it.
  async function submit(choice?: string) {
    const text = answer.trim()
    if ((!choice && !text) || busy) return
    busy = true; error = null
    try { await api.answerOperatorQuestion(question.id, { choice, text: text || undefined }, question.held_by ?? ''); done?.() }
    catch (e) { error = e instanceof Error ? e.message : String(e) }
    finally { busy = false }
  }
  async function cancel() {
    if (busy) return
    busy = true; error = null
    try { await api.cancelOperatorQuestion(question.id, askedOn); done?.() }
    catch (e) { error = e instanceof Error ? e.message : String(e) }
    finally { busy = false }
  }
</script>

<article class="qcard">
  <span class="age">{formatAge(question.created_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{ICON.report_message}</span>
  <div class="col">
  <div class="label"><em>Operator question</em>{#if !own}{' · on '}{nodeLabel(store.nodes, question.node_id)}{/if}{#if question.session_id}{' · '}<a href="/sessions/{question.session_id}">session</a>{/if}</div>
  <!-- An agent's words, rendered as its messages in the log are: Markdown,
       with nothing fetched and embedded HTML escaped. -->
  <div class="prompt md">{@html renderMessage(question.prompt)}</div>
  <!-- The note comes first, so it is there to fill before a choice sends it. -->
  <form class:choosing={choices.length > 0} onsubmit={(e) => { e.preventDefault(); void submit() }}>
    <input
      bind:value={answer}
      placeholder={choices.length ? 'Optional note, sent with a choice or on its own' : 'Free-text answer'}
      aria-label={choices.length ? 'Note' : 'Answer'}
      disabled={busy || answerHeld !== null}
    />
    {#each choices as choice}
      <button type="button" class="btn" onclick={() => submit(choice)} disabled={busy || answerHeld !== null}>{choice}</button>
    {/each}
    <button class="btn" class:p={!choices.length} type="submit" disabled={busy || answerHeld !== null || !answer.trim()}>
      {choices.length ? 'Send note only' : 'Answer'}
    </button>
    <button type="button" class="lnk d" onclick={cancel} disabled={busy || cancelHeld !== null} title={cancelHeld ?? undefined}>Cancel question</button>
  </form>
  {#if answerHeld ?? cancelHeld}<div class="why" title={HELD_TITLE}>{answerHeld ?? cancelHeld}</div>{:else if stale}<div class="why" title={STALE_TITLE}>{stale}</div>{/if}
  {#if error}<div class="error">{error}</div>{/if}
  </div>
</article>

<style>
  /* Waiting on you, like the rows beside it: the amber bar and wash. */
  .qcard {
    background: linear-gradient(90deg, var(--wash-wait), transparent 38%), var(--s1);
    box-shadow: inset 3px 0 0 var(--wait);
    border-radius: 0 6px 6px 0;
    padding: 10px 14px;
    display: grid;
    grid-template-columns: 52px 22px minmax(0, 1fr);
    column-gap: 10px;
    align-items: start;
  }
  /* The transcript's gutter: age, then the icon, then the card. */
  .age { font: 12px var(--mono); color: var(--dim); padding-top: 2px; white-space: nowrap; }
  .gi { font: 14px/20px var(--mono); text-align: center; color: var(--wait); }
  @media (max-width: 700px) {
    .qcard { grid-template-columns: 40px 18px minmax(0, 1fr); padding: 10px; }
  }
  .col { min-width: 0; }
  .label { font: 12px var(--mono); color: var(--dim); }
  .label em { font: 500 14px var(--sans); font-style: normal; color: var(--wait); }
  .prompt { margin: .4rem 0 .7rem; overflow-wrap: anywhere; }
  .md > :global(:first-child) { margin-top: 0; }
  .md > :global(:last-child) { margin-bottom: 0; }
  .md :global(p), .md :global(ul), .md :global(ol), .md :global(pre), .md :global(blockquote) { margin: 4px 0; }
  .md :global(ul), .md :global(ol) { padding-left: 2.5ch; }
  .md :global(code) { background: var(--s2); border-radius: 3px; padding: 0 3px; font: 12.5px var(--mono); }
  .md :global(pre) { background: var(--s2); border-radius: 4px; padding: 8px 10px; overflow-x: auto; }
  .md :global(pre code) { background: none; padding: 0; }
  .md :global(blockquote) { border-left: 2px solid var(--rule); padding-left: 1.5ch; color: var(--ink2); }
  form { display: flex; gap: 8px 12px; flex-wrap: wrap; align-items: center; }
  /* With choices, the note takes its own line above them. */
  .choosing input { flex-basis: 100%; }
  input {
    flex: 1 1 12rem;
    min-width: 0;
    background: var(--s2);
    color: var(--ink);
    border: 1px solid transparent;
    border-radius: 4px;
    padding: 6px 9px;
  }
  .error { color: var(--crit); margin-top: .4rem; font-size: 12.5px; }
  /* Why a control is off: its node cannot be reached. */
  .why { color: var(--dim); margin-top: .4rem; font: 11.5px var(--mono); }
</style>
