<script lang="ts">
  import { Banner, SectionHeader, Segmented } from '@tracon/ui/svelte'
  import { api } from '../lib/api'
  import Name from '../components/Name.svelte'
  import ScopeRef from '../components/ScopeRef.svelte'
  import { autogrow } from '../lib/autogrow'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { memoryIcon } from '../lib/memories'
  import { router } from '../lib/router.svelte'
  import { store } from '../lib/store.svelte'
  import type { Promotion, PromotionItem, PromotionVerdict } from '../lib/types'

  let { id }: { id: string } = $props()

  let promotion = $state<Promotion | null>(null)
  let items = $state<PromotionItem[]>([])
  let verdicts = $state<Record<string, { verdict: 'promote' | 'reject'; body?: string }>>({})
  let saved = $state<Record<string, PromotionVerdict>>({})
  let busy = $state(false)
  let error = $state<string | null>(null)
  let loaded = $state(false)

  function verdictOf(v: PromotionVerdict | undefined): 'promote' | 'reject' | undefined {
    return typeof v === 'string' ? v : v?.verdict
  }
  function bodyOf(v: PromotionVerdict | undefined): string | undefined {
    return typeof v === 'object' ? v.body : undefined
  }

  $effect(() => {
    void id
    loaded = false
    api
      .promotion(id)
      .then((d) => {
        promotion = d.promotion
        items = d.items
        saved = d.verdicts
        loaded = true
      })
      .catch((e) => {
        error = e instanceof Error ? e.message : String(e)
        loaded = true
      })
  })

  const pending = $derived(items.filter((i) => !saved[i.memory_id]))
  const chosen = $derived(Object.keys(verdicts).length)
  const open = $derived(promotion?.state === 'open')
  const promotedN = $derived(Object.values(saved).filter((v) => verdictOf(v) === 'promote').length)
  const rejectedN = $derived(Object.values(saved).filter((v) => verdictOf(v) === 'reject').length)
  /** A row's tone: what has been picked or decided for it; amber while it
   *  still waits on a verdict. */
  function toneOf(memoryId: string): 'ok' | 'dim' | 'wait' | 'none' {
    const v = verdictOf(saved[memoryId]) ?? verdicts[memoryId]?.verdict
    if (v === 'reject') return 'dim'
    if (v === 'promote') return saved[memoryId] ? 'ok' : 'none'
    return 'wait'
  }
  const VERDICTS = [
    { value: 'reject' as const, label: 'Reject' },
    { value: 'promote' as const, label: 'Promote' },
  ]

  function pick(memoryId: string, v: 'promote' | 'reject', defaultBody: string) {
    const current = verdicts[memoryId]
    verdicts = { ...verdicts, [memoryId]: { verdict: v, body: current?.body ?? defaultBody } }
  }
  function editBody(memoryId: string, body: string) {
    const current = verdicts[memoryId]
    if (!current) return
    verdicts = { ...verdicts, [memoryId]: { ...current, body } }
  }
  function all(v: 'promote' | 'reject') {
    const next: typeof verdicts = {}
    for (const i of pending) next[i.memory_id] = { verdict: v, body: i.body }
    verdicts = next
  }

  async function send() {
    if (!chosen) return
    busy = true
    error = null
    try {
      const res = await api.decidePromotion(id, verdicts)
      await store.refetch()
      if (res.state === 'decided') {
        router.go('/')
      } else {
        const d = await api.promotion(id)
        saved = d.verdicts
        verdicts = {}
      }
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
</script>

{#if !loaded}
  <div class="empty">Loading…</div>
{:else if !promotion}
  <Banner tone="crit" icon={ICON.failed} role="alert">
    <strong>not found</strong> · {error ?? 'no such batch'}
    {#snippet action()}<a class="lnk" href="/">Home</a>{/snippet}
  </Banner>
{:else}
  <div class="page decision-page">
    <div class="head" class:done={!open}>
      <span class="bar"></span>
      <span class="mono">{formatAge(promotion.created_ms, clock.now)}</span>
      <span class="t">
        <em>Memory batch</em>
        {items.length} {items.length === 1 ? 'memory' : 'memories'} proposed on {promotion.channel}
        <small
          >{open ? `open · ${chosen} of ${pending.length} picked` : `decided · ${promotedN} promoted · ${rejectedN} rejected`} · <Name id={promotion.id} /> · proposed {formatAge(promotion.created_ms, clock.now)} ago</small
        >
      </span>
    </div>
    {#if open}
      <p class="lede">Lessons agents proposed. <b>Promoted ones reach later sessions</b>; rejected ones are dropped.</p>
    {/if}

    <section class="lane">
      <SectionHeader variant="pill" detail={items.length} hint={open ? 'pick each, edit a promoted body if you like, then send' : ''}>
        proposed
        {#snippet aside()}
          {#if open && pending.length > 1}
            <button class="lnk" type="button" onclick={() => all('promote')}>Promote all</button>
            <button class="lnk d" type="button" onclick={() => all('reject')}>Reject all</button>
          {/if}
        {/snippet}
      </SectionHeader>
      {#each items as it (it.memory_id)}
        {@const done = saved[it.memory_id]}
        {@const doneVerdict = verdictOf(done)}
        {@const entry = verdicts[it.memory_id]}
        {@const v = entry?.verdict}
        <div class="qrow gutter tone-{toneOf(it.memory_id)} mem">
          <span class="age">{formatAge(it.created_ms, clock.now)}</span>
          <span class="gi" aria-hidden="true" title={it.kind}>{it.supersedes ? ICON.edit : memoryIcon(it.kind)}</span>
          <div>
            {#if it.supersedes}
              <div class="replaces">
                <span class="tag">replaces</span>{#if it.replaces}<span class="tag">{it.replaces.kind} · {it.replaces.scope}</span>{it.replaces.body}{:else}<Name id={it.supersedes} label="a memory" /> no longer held{/if}
                {#if !done && it.replaces && ['active', 'promoted'].includes(it.replaces.state)}<small>Promoting this retires it; rejecting leaves it as it is.</small>{:else if !done}<small>Already {it.replaces?.state ?? 'gone'}.</small>{/if}
              </div>
            {/if}
            <div class="ti"><span class="tag">{it.kind}</span>{bodyOf(done) ?? it.body}</div>
            {#if !done && v === 'promote'}
              <textarea
                class="input on-s1"
                aria-label="Body to promote"
                value={entry?.body ?? it.body}
                use:autogrow={entry?.body ?? it.body}
                oninput={(e) => editBody(it.memory_id, (e.currentTarget as HTMLTextAreaElement).value)}
                spellcheck="false"
              ></textarea>
            {/if}
            <div class="qrow-meta">
              <span>{it.scope}</span>
              {#if it.scope_ref}<span>{#if it.scope === 'project'}<span class="i" aria-hidden="true">{ICON.repo}</span>{/if}<ScopeRef channel={promotion.channel} scope={it.scope} ref={it.scope_ref} /></span>{/if}
              <span>confidence {Math.round(it.confidence * 100)}%</span>
              {#if it.source_session}<span><Name kind="session" id={it.source_session} href="/sessions/{it.source_session}" /></span>{/if}
            </div>
          </div>
          <span class="side">
            {#if done}
              <span class="chip" class:off={doneVerdict === 'reject'}>{doneVerdict === 'promote' ? 'promoted' : 'rejected'}</span>
            {:else}
              <Segmented compact label="Verdict" options={VERDICTS} value={v ?? ('' as 'promote')} onchange={(next) => pick(it.memory_id, next, it.body)} />
            {/if}
          </span>
        </div>
      {/each}
    </section>

    {#if open}
      <div class="decide">
        <button class="btn p" type="button" disabled={busy || !chosen} onclick={send}
          >Send {chosen ? `${chosen} verdict${chosen === 1 ? '' : 's'}` : 'verdicts'}</button
        >
        <span class="count">{chosen} of {pending.length} picked{chosen && chosen < pending.length ? ' · the rest stay open' : ''}</span>
        <span class="spacer"></span>
        <a class="lnk" href="/">Back</a>
        {#if error}<small class="note crit">{error}</small>{/if}
      </div>
    {/if}
  </div>
{/if}

<style>
  .page {
    display: grid;
    gap: 14px;
    min-width: 0;
  }
  .lede {
    color: var(--ink2);
    max-width: 62ch;
    margin: 0;
    font-size: 13.5px;
  }
  .lede b {
    color: var(--ink);
    font-weight: 600;
  }
  .lane {
    display: grid;
    gap: 4px;
  }
  /* A proposed memory's body is prose: it wraps. */
  .mem .ti {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    overflow: visible;
  }
  .mem .ti > .tag {
    margin-right: 8px;
    vertical-align: 1px;
  }
  .mem.tone-dim .ti {
    color: var(--dim);
  }
  .mem textarea {
    display: block;
    width: 100%;
    min-height: 56px;
    margin-top: 6px;
  }
  /* On a row (already --s1) the compact track steps up one surface. */
  .mem :global(.segmented.compact) {
    background: var(--s2);
  }
  .replaces {
    margin: 0 0 8px;
    padding-left: 10px;
    border-left: 2px solid var(--s3);
    color: var(--ink2);
    font-size: 13.5px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .replaces .tag {
    margin-right: 6px;
  }
  .replaces small {
    display: block;
    font: 11.5px var(--mono);
    color: var(--dim);
    margin-top: 3px;
  }
  .count {
    font: 12px var(--mono);
    color: var(--dim);
  }
  .spacer {
    flex: 1;
  }
  .note {
    flex-basis: 100%;
    font: 12.5px var(--mono);
  }
  @media (max-width: 700px) {
    .decide .btn.p {
      flex: 1 1 100%;
    }
    .spacer {
      display: none;
    }
  }
</style>
