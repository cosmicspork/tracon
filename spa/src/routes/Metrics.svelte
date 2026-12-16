<script lang="ts">
  import { Banner, Empty, Help, LoadGate, SectionHeader, Segmented } from '@tracon/ui/svelte'
  import { api } from '../lib/api'
  import { codexLimitLabel, formatCodexLimits, formatTokens } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { Loader } from '../lib/loader.svelte'
  import { router } from '../lib/router.svelte'
  import { localDate, type UsageView, usageSearch, usageView, usageWindow } from '../lib/routes'
  import { store } from '../lib/store.svelte'
  import type { ChannelMetrics, InfraSpend, InfraTotal, UsageTotal } from '../lib/types'
  import {
    formatHours,
    type InfraGroup,
    infraCsvHref,
    infraKey,
    infraParams,
    infraSpendLine,
    usageCost,
    usageCsvHref,
    usageHeading,
    usageKey,
    usageParams,
    usageProviders,
    usageSpan,
  } from '../lib/usageReport'

  // The view lives in the address, so a reload or a shared link shows the same numbers.
  const view = $derived(usageView(router.search))
  const usage = new Loader<{ rows: ChannelMetrics[]; note: string }>()
  const breakdown = new Loader<UsageTotal[]>()
  const infra = new Loader<{ totals: InfraTotal[]; spend: InfraSpend }>()
  let infraGroup = $state<InfraGroup>('day')

  $effect(() => {
    const since = usageWindow(view).since
    usage.load(String(since), () =>
      api.metrics(since).then((d) => ({ rows: d.channels, note: d.note })),
    )
  })
  $effect(() => {
    const params = usageParams(view)
    breakdown.load(usageSearch(view), () => api.usage(params).then((d) => d.totals))
  })
  $effect(() => {
    const params = infraParams(view, infraGroup)
    infra.load(String(params), () => api.usageInfra(params))
  })
  const infraRows = $derived(infra.value?.totals ?? [])
  const spend = $derived(infra.value?.spend ?? null)
  const infraLabel = $derived(
    infraGroup === 'day' ? 'Day' : infraGroup === 'channel' ? 'Channel' : infraGroup === 'size' ? 'Size' : 'Session',
  )
  const rows = $derived(usage.value?.rows ?? [])
  const note = $derived(usage.value?.note ?? '')
  const totals = $derived(breakdown.value ?? [])
  const providers = $derived(usageProviders(store.providers.map((p) => p.name), totals, view.provider))
  const keyLabel = $derived(view.group === 'model' ? 'Model' : view.group === 'day' ? 'Day' : 'Session')
  const label = $derived(view.days !== null && !view.to ? `last ${view.days} days` : usageSpan(view))

  function show(next: Partial<UsageView>) {
    router.go(`/usage${usageSearch({ ...view, ...next })}`)
  }
  function preset(days: number) {
    show({ days, from: null, to: null })
  }
  /**
   * A custom range keeps the other end where it is, or today when it had
   * none. A From after the To swaps the two, so the range is never empty.
   */
  function range(from: string, to: string) {
    const start = from || localDate(usageWindow(view).since)
    const end = to || localDate(Date.now())
    show(start <= end ? { days: null, from: start, to: end } : { days: null, from: end, to: start })
  }
  // The window as the segmented choice: none marked while a custom range is set.
  const WINDOWS = [
    { value: '7', label: '7d' },
    { value: '30', label: '30d' },
    { value: '90', label: '90d' },
  ]
  const windowValue = $derived(view.days !== null && !view.from && !view.to ? String(view.days) : '')
  // Today's spend against the limit, as the meter's fill.
  const spendFill = $derived(spend && spend.limit_usd ? Math.min(100, Math.round((spend.today_usd / spend.limit_usd) * 100)) : 0)
  const infraWithChannel = $derived(infraGroup === 'day' || infraGroup === 'session')
  function num(x: number | null, f: (n: number) => string = (n) => n.toFixed(1)): string {
    return x === null ? '—' : f(x)
  }
  function dur(s: number): string {
    const m = Math.round(s / 60)
    return m < 60 ? `${m}m` : `${Math.floor(m / 60)}h${String(m % 60).padStart(2, '0')}`
  }
</script>

<div class="page">
  <div class="phead">
    <h1 class="h4">Usage <b>{label} · as seen from {store.node?.name ?? 'this node'}</b></h1>
  </div>
  <div class="toolbar">
    <Segmented compact label="Window" options={WINDOWS} value={windowValue} onchange={(d) => preset(Number(d))} />
    <label class="pick range"><span aria-hidden="true">{ICON.duration}</span>
      <input class="input mono" type="date" aria-label="From" value={view.from ?? localDate(usageWindow(view).since)} onchange={(e) => range(e.currentTarget.value, view.to ?? '')} /><span class="to">–</span><input class="input mono" type="date" aria-label="To" value={view.to ?? localDate(Date.now())} onchange={(e) => range(view.from ?? '', e.currentTarget.value)} />
    </label>
  </div>
  <p class="counted">
    {note || "This node's view."}{#if view.to} Channel outcomes run to now.{/if}
    <Help label="About what is counted"
      >Only calls through this node's gateway count. External agent lanes call their models directly and are left out. Turns the
      gateway couldn't count show as unmetered.</Help
    >
  </p>

  <section class="sec">
    <SectionHeader variant="pill" detail={rows.length} hint={`outcomes ${usageSpan(view)}`}>channels</SectionHeader>
    <LoadGate status={usage} what="usage" rows={2} onretry={() => usage.retry()} retrying={usage.pending}>
      {#if rows.length === 0}
        <Empty>No usage in this window.</Empty>
      {:else}
        <div class="chans">
          {#each rows as r (r.channel)}
            <div class="card on-s1">
              <div class="chead"><b>{r.channel}</b><span class="scope">{r.sessions} {r.sessions === 1 ? 'session' : 'sessions'}</span></div>
              <div class="stats">
                <div class="stat"><b>{num(r.approvals_per_accepted_change)}</b><span>approvals / accepted</span></div>
                <div class="stat"><b>{num(r.tokens_per_accepted_change, formatTokens)}</b><span>tokens / accepted</span></div>
                <div class="stat"><b>{num(r.seconds_to_first_verified_candidate, dur)}</b><span>to verified work</span></div>
                <div class="stat"><b class:u={r.cost_usd === null}>{r.cost_usd === null ? 'unpriced' : `$${r.cost_usd.toFixed(2)}`}</b><span>model cost</span></div>
              </div>
              <dl class="figs">
                <div><dt>Accepted</dt><dd>{r.accepted_changes}</dd></div>
                <div><dt>Rejected</dt><dd>{r.rejected_changes}</dd></div>
                <div><dt>Verified sessions</dt><dd>{r.verified_sessions}</dd></div>
                <div><dt>Session setup failures</dt><dd>{r.setup_failures}</dd></div>
                <div><dt>Human interventions</dt><dd>{r.interventions}</dd></div>
                <div><dt>Request waiting</dt><dd>{dur(r.human_wait_seconds)}</dd></div>
                <div><dt>Human time</dt><dd>{dur(r.human_seconds)}</dd></div>
                <div><dt>Agent time</dt><dd>{dur(r.agent_seconds)}</dd></div>
                <div><dt>Tokens</dt><dd>{formatTokens(r.tokens)}</dd></div>
                <div>
                  <dt>Infra cost</dt>
                  <dd class:u={r.infra_cost_usd == null}>{r.infra_cost_usd == null ? (r.sandbox_hours ? 'unpriced' : '—') : `$${r.infra_cost_usd.toFixed(2)}`}{#if r.sandbox_hours}<small>{formatHours(r.sandbox_hours)} of sandboxes</small>{/if}</dd>
                </div>
                {#if r.codex_limits}
                  <div class="wide">
                    <dt title="Last reported by the subscription. The ChatGPT admin console is authoritative.">{r.codex_limits.limit_id === 'codex' ? `${r.codex_limits.provider} plan` : codexLimitLabel(r.codex_limits)}</dt>
                    <dd>{#each formatCodexLimits(r.codex_limits) as line, i (i)}{#if i === 0}<span class:crit={line.startsWith('limit reached')}>{line}</span>{:else}<small class:crit={line.startsWith('limit reached')}>{line}</small>{/if}{/each}</dd>
                  </div>
                {/if}
              </dl>
            </div>
          {/each}
        </div>
      {/if}
    </LoadGate>
  </section>

  <section class="sec">
    <SectionHeader variant="pill" detail={totals.length} hint="each call the gateway forwarded">{usageHeading(view).toLowerCase()}</SectionHeader>
    <div class="toolbar">
      <label class="pick"><span class="k">provider</span>
        <select class="select" aria-label="Provider" value={view.provider ?? ''} onchange={(e) => show({ provider: e.currentTarget.value || null })}>
          <option value="">all</option>
          {#each providers as p (p)}<option value={p}>{p}</option>{/each}
        </select>
      </label>
      <label class="pick"><span class="k">rows</span>
        <select class="select" aria-label="Rows" value={view.group} onchange={(e) => show({ group: e.currentTarget.value as UsageView['group'] })}>
          <option value="model">per model</option>
          <option value="day">per day</option>
          <option value="session">per session</option>
        </select>
      </label>
      <a class="lnk csv" href={usageCsvHref(view)} download>Download CSV</a>
    </div>
    <LoadGate status={breakdown} what="usage by provider" rows={2} onretry={() => breakdown.retry()} retrying={breakdown.pending}>
      {#if totals.length === 0}
        <Empty>No model calls{view.provider ? ` to ${view.provider}` : ''} in this window.</Empty>
      {:else}
        <div class="tablewrap">
          <table class="dt">
            <thead>
              <tr><th>{keyLabel}</th><th>Channel</th><th>Provider</th><th class="num">Requests</th><th class="num">Input</th><th class="num">Output</th><th class="num">Cache read</th><th class="num">Sessions</th><th class="num">Cost</th></tr>
            </thead>
            <tbody>
              {#each totals as t, i (i)}
                <tr>
                  <td title={t.session_id ?? undefined}>{@render usageKeyCell(t)}</td>
                  <td>{t.channel}</td>
                  <td>{t.provider}</td>
                  <td class="num">{t.requests}</td>
                  <td class="num">{formatTokens(t.input_tokens)}</td>
                  <td class="num">{formatTokens(t.output_tokens)}</td>
                  <td class="num">{formatTokens(t.cache_read_tokens)}</td>
                  <td class="num">{t.sessions}</td>
                  <td class="num" class:u={t.cost_usd === null}>{usageCost(t.cost_usd)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
        <div class="plist">
          {#each totals as t, i (i)}
            <div class="prow">
              <div class="l1"><span class="k">{@render usageKeyCell(t)}</span><span class="v" class:u={t.cost_usd === null}>{usageCost(t.cost_usd)}</span></div>
              <div class="qrow-meta"><span>{t.channel}</span><span>{t.provider}</span><span>{t.requests} req</span><span>{t.sessions} {t.sessions === 1 ? 'session' : 'sessions'}</span></div>
              <div class="qrow-meta"><span>in {formatTokens(t.input_tokens)}</span><span>out {formatTokens(t.output_tokens)}</span><span>cache {formatTokens(t.cache_read_tokens)}</span></div>
            </div>
          {/each}
        </div>
      {/if}
    </LoadGate>
  </section>

  <section class="sec">
    <SectionHeader variant="pill" detail={infraRows.length} hint="sandboxes on DigitalOcean">infrastructure</SectionHeader>
    <LoadGate status={infra} what="infrastructure cost" rows={2} onretry={() => infra.retry()} retrying={infra.pending}>
      {#if spend}
        {#if spend.state === 'at'}
          <Banner tone="crit" icon={ICON.failed}>
            <strong>limit reached</strong> {infraSpendLine(spend)} · no new session goes to DigitalOcean and no web search is sent today{#if spend.running}{` · ${spend.running} running`}{/if}
            {#snippet action()}{@render spendHelp()}{/snippet}
          </Banner>
        {:else if spend.state === 'near'}
          <Banner tone="dim" icon={ICON.warning}>
            <strong>near the limit</strong> {infraSpendLine(spend)}{#if spend.running}{` · ${spend.running} running`}{/if}
            {#snippet action()}{@render spendHelp()}{/snippet}
          </Banner>
        {:else}
          <div class="spend">
            {#if spend.limit_usd}<span class="meter-bar" style:--meter-fill="{spendFill}%"><i></i></span>{/if}
            <span>{infraSpendLine(spend)}{#if spend.running}{` · ${spend.running} running`}{/if}</span>
            {@render spendHelp()}
          </div>
        {/if}
      {/if}
      <div class="toolbar">
        <label class="pick"><span class="k">rows</span>
          <select class="select" aria-label="Rows" value={infraGroup} onchange={(e) => (infraGroup = e.currentTarget.value as InfraGroup)}>
            <option value="day">per day</option>
            <option value="channel">per channel</option>
            <option value="session">per session</option>
            <option value="size">per size</option>
          </select>
        </label>
        <a class="lnk csv" href={infraCsvHref(view, infraGroup)} download>Download CSV</a>
      </div>
      {#if infraRows.length === 0}
        <Empty>No sandboxes on DigitalOcean in this window.</Empty>
      {:else}
        <div class="tablewrap">
          <table class="dt">
            <thead>
              <tr><th>{infraLabel}</th>{#if infraWithChannel}<th>Channel</th>{/if}{#if infraGroup === 'session'}<th>Size</th>{/if}<th>Provider</th><th class="num">Sandboxes</th><th class="num">Hours</th><th class="num">Cost</th></tr>
            </thead>
            <tbody>
              {#each infraRows as t, i (i)}
                <tr>
                  <td title={t.session_id ?? undefined}>{@render infraKeyCell(t)}</td>
                  {#if infraWithChannel}<td>{t.channel ?? '—'}</td>{/if}
                  {#if infraGroup === 'session'}<td>{t.size ?? 'default'}</td>{/if}
                  <td>{t.provider}</td>
                  <td class="num">{t.sandboxes}</td>
                  <td class="num">{formatHours(t.hours)}</td>
                  <td class="num" class:u={t.cost_usd === null} title={t.unpriced ? `${t.unpriced} unpriced` : undefined}>{usageCost(t.cost_usd)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
        <div class="plist">
          {#each infraRows as t, i (i)}
            <div class="prow">
              <div class="l1"><span class="k">{@render infraKeyCell(t)}</span><span class="v" class:u={t.cost_usd === null}>{usageCost(t.cost_usd)}</span></div>
              <div class="qrow-meta">
                {#if infraWithChannel}<span>{t.channel ?? '—'}</span>{/if}
                {#if infraGroup === 'session'}<span>{t.size ?? 'default'}</span>{/if}
                <span>{t.provider}</span>
                <span>{t.sandboxes} {t.sandboxes === 1 ? 'sandbox' : 'sandboxes'}</span>
                <span>{formatHours(t.hours)}</span>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </LoadGate>
  </section>

  <details class="card methodology">
    <summary>How Usage is calculated</summary>
    <dl class="kv">
      <dt>Time to verified work</dt><dd>Mean time from session start to its first candidate passing every required check.</dd>
      <dt>Setup failures</dt><dd>Sessions that failed before their harness started.</dd>
      <dt>Interventions</dt><dd>Permission answers, review decisions, answered questions, pause and resume.</dd>
      <dt>Request waiting</dt><dd>Each request's wait plus review submit→decision. Overlaps add up.</dd>
      <dt>Tokens per accepted</dt><dd>Tokens of the sessions behind accepted reviews.</dd>
      <dt>Model cost</dt><dd>Tokens at each provider's configured price. Priced providers only.</dd>
      <dt>Infra cost</dt><dd>DigitalOcean sandbox time, create to destroy, at its size's hourly price when it was made. Sandboxes are kept warm, so idle time counts. An estimate: checkpoint storage is not included.</dd>
      <dt>Human · agent time</dt><dd>Request→answer and review claim→decision · session start→end.</dd>
      <dt>By provider</dt><dd>Each call the gateway forwarded, by local day. Input excludes cache reads, which are free.</dd>
    </dl>
  </details>
</div>

{#snippet usageKeyCell(t: UsageTotal)}
  {#if view.group === 'session' && t.session_id}<a class="lnk" href={`/sessions/${t.session_id}`}>{usageKey(t, view)}</a>{:else}{usageKey(t, view)}{/if}
{/snippet}

{#snippet infraKeyCell(t: InfraTotal)}
  {#if infraGroup === 'session' && t.session_id}<a class="lnk" href={`/sessions/${t.session_id}`}>{infraKey(t, infraGroup)}</a>{:else}{infraKey(t, infraGroup)}{/if}
{/snippet}

{#snippet spendHelp()}
  <Help label="About the infrastructure limit"
    >Set in node.toml as <code>[spend] infra_usd_per_day</code>; unset or 0 means no limit. It counts sandbox time and
    <code>web_search</code> calls (each at <code>[search] usd_per_search</code>). At the limit, new sessions stay off
    DigitalOcean and no search is sent until the local day turns. Running sandboxes are not stopped.</Help
  >
{/snippet}

<style>
  .page {
    display: grid;
    gap: 14px;
    min-width: 0;
  }
  .sec {
    display: grid;
    gap: 8px;
    min-width: 0;
  }
  .range input[type='date'] {
    background-color: transparent;
    padding: 6px 4px;
    color-scheme: inherit;
  }
  .range input[type='date']::-webkit-calendar-picker-indicator {
    opacity: 0.55;
  }
  .to {
    color: var(--dim);
  }
  .counted {
    margin: -6px 0 0;
    font-size: 12.5px;
    color: var(--ink2);
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  /* One card per channel: its headline figures, then every other figure as
     label | value pairs. */
  .chans {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 380px), 1fr));
    gap: 10px;
  }
  .chans b {
    overflow-wrap: anywhere;
  }
  .stats {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 8px;
  }
  .stat {
    background: var(--s2);
    border-radius: 4px;
    padding: 8px 10px;
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .stat b {
    font: 600 18px/1.2 var(--sans);
    color: var(--ink);
  }
  .stat b.u {
    font: 13px/22px var(--sans);
    color: var(--dim);
  }
  .stat span {
    font: 11.5px var(--sans);
    color: var(--dim);
  }
  .figs {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0 20px;
    margin: 0;
    font-size: 13px;
  }
  .figs > div {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    padding: 4px 0;
    border-top: 1px solid var(--rule);
  }
  .figs > .wide {
    grid-column: 1 / -1;
  }
  .figs dt {
    color: var(--ink2);
  }
  .figs dd {
    margin: 0;
    font: 12.5px var(--mono);
    color: var(--ink);
    text-align: right;
  }
  .figs dd.u {
    color: var(--dim);
  }
  .figs dd small {
    display: block;
    font: 11.5px var(--sans);
    color: var(--dim);
  }
  .figs .crit {
    color: var(--crit);
  }
  .csv {
    margin-left: auto;
  }
  .k {
    color: var(--dim);
  }
  .tablewrap {
    background: var(--s1);
    border-radius: 6px;
    padding: 4px 6px;
    overflow-x: auto;
  }
  .tablewrap .u {
    color: var(--dim);
  }
  /* On a phone a table becomes a list: the row's key and its cost on the
     first line, the rest as wrapping meta lines. */
  .plist {
    display: none;
    gap: 4px;
  }
  .prow {
    background: var(--s1);
    border-radius: 4px;
    padding: 10px 12px;
    display: grid;
    gap: 3px;
  }
  .l1 {
    display: flex;
    justify-content: space-between;
    gap: 10px;
    align-items: baseline;
  }
  .l1 .k {
    font: 500 13.5px var(--sans);
    color: var(--ink);
    overflow-wrap: anywhere;
    min-width: 0;
  }
  .v {
    font: 12.5px var(--mono);
    color: var(--ink);
    white-space: nowrap;
  }
  .v.u {
    color: var(--dim);
  }
  .spend {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
    font: 12.5px var(--mono);
    color: var(--ink2);
    background: var(--s1);
    border-radius: 4px;
    padding: 8px 14px;
  }
  .spend .meter-bar {
    --meter-width: 120px;
  }
  .methodology > summary {
    cursor: pointer;
    font: 600 12.5px var(--sans);
    color: var(--ink);
  }
  .methodology dl {
    font: 12.5px var(--sans);
  }
  .methodology dt {
    color: var(--ink);
  }
  .methodology dd {
    color: var(--ink2);
    max-width: 78ch;
  }
  @media (max-width: 700px) {
    .stats {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .figs {
      grid-template-columns: minmax(0, 1fr);
    }
    .tablewrap {
      display: none;
    }
    .plist {
      display: grid;
    }
    .csv {
      margin-left: 0;
    }
  }
</style>
