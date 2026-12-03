<script lang="ts">
  // Who is working in this session: the session itself and each sub-agent it
  // started, with status, type, model and usage, and what the sub-agents spent
  // between them. Choosing a sub-agent shows its own transcript.
  import { spent } from '../lib/budget'
  import { formatTokens } from '../lib/format'
  import { spendOf, spendWords, statusTone, subagentTotal, type Subagent } from '../lib/subagents'
  import type { Session } from '../lib/types'

  let {
    session,
    subagents,
    focused = null,
    onfocus,
  }: {
    session: Session
    subagents: Subagent[]
    focused?: string | null
    onfocus: (id: string | null) => void
  } = $props()

  const total = $derived(subagentTotal(subagents))
  const working = $derived(subagents.filter((s) => s.status === 'working').length)
  const model = (m: string | null) => (m ? (m.split('/').at(-1) ?? m) : 'its parent’s model')
</script>

<details class="roster" open>
  <summary>
    Agents <span class="dim">· {subagents.length} {subagents.length === 1 ? 'sub-agent' : 'sub-agents'}{working ? `, ${working} working` : ''}</span>
  </summary>
  <ol>
    <li>
      <button type="button" class="row" class:on={focused === null} onclick={() => onfocus(null)}>
        <span class="name">this session</span>
        <span class="dim">{session.harness_id}</span>
        <span class="dim">{model(session.model)}</span>
        <span class="use">{formatTokens(spent(session))} tokens</span>
      </button>
    </li>
    {#each subagents as s (s.id)}
      <li>
        <button type="button" class="row" class:on={focused === s.id} onclick={() => onfocus(s.id)}>
          <span class="name">{s.name} <span class={statusTone(s.status)}>· {s.status}</span></span>
          <span class="dim">{s.agent_type}</span>
          <span class="dim">{model(s.model)}</span>
          <span class="use">{spendWords(spendOf(s))}</span>
        </button>
      </li>
    {/each}
  </ol>
  <p class="dim total">Sub-agents spent {spendWords(total)}, counted in the session's own spend.</p>
</details>

<style>
  .roster {
    margin: 12px 0;
    border: 1px solid var(--rule);
    border-radius: 8px;
    padding: 8px 12px;
  }
  summary {
    cursor: pointer;
    font: 13px var(--sans);
  }
  ol {
    list-style: none;
    margin: 8px 0 0;
    padding: 0;
  }
  .row {
    display: grid;
    grid-template-columns: minmax(0, 2fr) minmax(0, 1fr) minmax(0, 1fr) auto;
    gap: 10px;
    width: 100%;
    text-align: left;
    background: none;
    border: 0;
    border-radius: 6px;
    padding: 6px 8px;
    font: 13px var(--sans);
    color: var(--ink);
    cursor: pointer;
  }
  .row:hover,
  .row.on {
    background: var(--wash, rgba(127, 127, 127, 0.08));
  }
  .row > span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .use {
    font: 12px var(--mono);
    color: var(--ink2);
  }
  .dim {
    color: var(--dim);
  }
  .acc {
    color: var(--acc);
  }
  .ok {
    color: var(--ok);
  }
  .crit {
    color: var(--crit);
  }
  .wait {
    color: var(--wait);
  }
  .total {
    margin: 8px 8px 2px;
    font-size: 12px;
  }
  @media (max-width: 700px) {
    .row {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .row > span:nth-child(2),
    .row > span:nth-child(3) {
      display: none;
    }
  }
</style>
