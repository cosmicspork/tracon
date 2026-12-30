<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  // Each `[[mcp_server]]` as the node sees it: whether it could be listed,
  // and how a call to each of its tools is answered now. The entries
  // themselves are edited in Configuration, where every node.toml table is.
  import { onMount } from 'svelte'
  import { api } from '../../lib/api'
  import type { McpServerStatus } from '../../lib/types'

  let servers = $state<McpServerStatus[] | null>(null)
  let error = $state('')
  let busy = $state(false)

  async function load(refresh = false) {
    busy = true
    try {
      servers = (await api.mcpServers(refresh)).servers
      error = ''
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = false
    }
  }

  function age(secs: number | null): string {
    if (secs === null) return ''
    if (secs < 60) return 'just now'
    if (secs < 3600) return `${Math.floor(secs / 60)} min ago`
    return `${Math.floor(secs / 3600)} h ago`
  }

  /** How many tools run unasked only because the server marks them read-only. */
  function hinted(server: McpServerStatus): string {
    const n = server.tools.filter((tool) => tool.by_read_hint).length
    return `its read-only marks are trusted: ${n} tool${n === 1 ? '' : 's'} run${n === 1 ? 's' : ''} because of one`
  }

  const word = { allow: 'Runs', ask: 'Asked', deny: 'Refused' } as const

  onMount(() => void load())
</script>

<!-- Nothing configured and nothing to set up: not shown (#1300). An entry
     is added in Configuration, which lists [[mcp_server]] with the rest. -->
{#if error || !servers || servers.length}
<Card
  id="mcp-servers"
  title="MCP servers"
  note="Other MCP servers whose tools sessions reach through this node, as <server>__<tool>. Only the node speaks to them. Each tool runs, is asked or is refused by the allow, ask and deny lists of its entry, under a signed policy denial."
>
  {#snippet actions()}
    <button class="lnk" onclick={() => void load(true)} disabled={busy}>{busy ? 'Listing…' : 'List again'}</button>
  {/snippet}
  {#if error}
    <p class="crit">{error}</p>
  {:else if !servers}
    <p class="dim">Listing…</p>
  {:else}
    <ul class="srows servers">
      {#each servers as server (server.name)}
        <li class="srow" class:tone-crit={Boolean(server.error)}>
          <div class="grow">
          <div class="nm">{server.name} <span class="where">{server.command ? `${server.command} (stdio)` : server.url}</span></div>
          <div class="qrow-meta">
            <span>{server.channels.length ? `channels: ${server.channels.join(', ')}` : 'serves no channel'}</span>
            <span>{server.remote ? 'offered to remote agents' : 'not offered to remote agents'}</span>
            {#if server.trust_read_hints}<span>{hinted(server)}</span>{/if}
            {#if server.command}<span>{server.running?.length ? `running for ${server.running.join(', ')}` : 'not running'}</span>{/if}
            {#if server.preview}<span>previews its asked calls</span>{/if}
            {#if server.credential}<span>credential <code>{server.credential}</code></span>{/if}
            {#each Object.entries(server.headers ?? {}) as [header, credential] (header)}<span>{header} from <code>{credential}</code></span>{/each}
            {#if server.listed}<span>{server.tools.length} tool{server.tools.length === 1 ? '' : 's'}, listed {age(server.listed_secs_ago)}</span>{/if}
          </div>
          {#if server.error}
            <p class="crit">{server.listed ? 'Last listing failed: ' : ''}{server.error}</p>
          {/if}
          {#if server.last_exit}
            <p class="dim">Last exit: {server.last_exit}</p>
          {/if}
          {#if server.listed}
            <ul class="tools">
              {#each server.tools as tool (tool.name)}
                <li title={tool.description}>
                  <code>{tool.remote}</code>
                  <span class="answer">
                    {#if tool.by_read_hint}<span class="dim">marked read-only by the server</span>{/if}
                    <span class="chip {tool.decision}" title={tool.rule_id ?? 'no rule names it'}>{word[tool.decision]}</span>
                  </span>
                </li>
              {/each}
            </ul>
          {/if}
          </div>
          <div class="ra"><a class="lnk" href="#nodes">Edit</a></div>
        </li>
      {/each}
    </ul>
  {/if}
</Card>
{/if}

<style>
  .where { font: 12px var(--mono); color: var(--dim); margin-left: 6px; overflow-wrap: anywhere; }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .meta {
    margin: 2px 0 0;
    color: var(--ink2);
    font-size: 0.9em;
  }
  .tools {
    display: grid;
    gap: 4px;
    margin-top: 6px;
  }
  .tools li {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    min-width: 0;
  }
  .tools code {
    overflow-wrap: anywhere;
    min-width: 0;
  }
  .answer {
    display: flex;
    align-items: baseline;
    justify-content: flex-end;
    flex-wrap: wrap;
    gap: 2px 8px;
    font-size: 0.9em;
  }
  .chip {
    font-size: 0.85em;
    padding: 0 6px;
    border-radius: 4px;
    background: var(--s2);
    white-space: nowrap;
  }
  .chip.allow {
    color: var(--ok);
  }
  .chip.deny {
    color: var(--crit);
  }
  /* The dot says what the word does. */
  .chip.deny::before {
    background: var(--crit);
  }
  .chip.ask {
    color: var(--wait);
  }
  .chip.ask::before {
    background: var(--wait);
  }
  .dim {
    color: var(--dim);
    margin: 0;
  }
  .crit {
    color: var(--crit);
    margin: 0;
    overflow-wrap: anywhere;
  }
</style>
