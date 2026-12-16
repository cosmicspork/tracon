<script lang="ts">
  import { Card } from '@tracon/ui/svelte'
  // Each installed plugin: how a call to each of its tools is answered now,
  // and the processes the node runs of it, one per channel that used it,
  // with their state and the last lines each wrote. Checking for an update
  // (which raises an update card) and rolling back are here; installing and
  // removing stay with `tracon plugin`. A peer is administered the same way
  // from here (`node`), each change with the operator's word for it; its
  // processes' logs stay on it.
  import { untrack } from 'svelte'
  import { settingsNode } from '../../lib/settingsNode.svelte'
  import PluginIcon from '../PluginIcon.svelte'
  import { hasPlugin, pluginIconUrl } from '../../lib/nav'
  import { navigation } from '../../lib/navigation.svelte'
  import { api } from '../../lib/api'
  import { peerFailure } from '../../lib/peer-admin'
  import { store } from '../../lib/store.svelte'
  import { rollbackNote, rolledBack, updateFailure, updateNote, waitingCard, type PluginNote } from '../../lib/plugin-actions'
  import type { PluginInstance, PluginSummary } from '../../lib/types'

  /** The channels an update card can go to. "The default channel" (the
      node's `[session] default_channel`) is offered beside them only when the
      node has one; otherwise the first of these is picked. */
  let { channels = [] }: { channels?: string[] } = $props()

  /** The node administered, as Settings' switcher picks it: empty for this
      one, or a peer's id. */
  const node = $derived(settingsNode.node)
  let plugins = $state<PluginSummary[] | null>(null)
  let error = $state('')
  let busy = $state(false)
  /** Open log views, by `plugin/channel`. */
  let logs = $state<Record<string, string[] | string>>({})
  let restarting = $state<Record<string, boolean>>({})
  /** The channel update cards go to: one picked, or '' for the node's default. */
  let channel = $state('')
  /** The administered node's `[session] default_channel`, '' when it has none
      or does not say (only the serving node's row carries it). */
  const nodeDefault = $derived(
    (node ? store.nodes.find((n) => n.id === node)?.default_channel : store.node?.default_channel) || '',
  )
  // A default that would be refused is never the choice: with none set,
  // cards go to a real channel.
  $effect(() => {
    if (!nodeDefault && !channels.includes(channel)) channel = channels[0] ?? ''
  })
  /** Why Check for update cannot be sent, when there is nowhere for its card to go. */
  const noCardChannel = $derived(
    !nodeDefault && !channel
      ? 'The node has no channel to raise an update card on: add a channel, or set [session] default_channel.'
      : '',
  )
  /** A request in flight for a plugin, by name. */
  let acting = $state<Record<string, 'update' | 'rollback'>>({})
  /** The plugin whose rollback waits on the in-page confirmation. */
  let confirming = $state<string | null>(null)
  /** What each row says of its last update check or rollback. */
  let notes = $state<Record<string, PluginNote>>({})

  async function load() {
    busy = true
    const reading = node
    try {
      const read = (await api.plugins(reading)).plugins.filter((p) => p.state !== 'removed')
      if (reading !== node) return
      plugins = read
      error = ''
    } catch (cause) {
      if (reading !== node) return
      error = peerFailure(store.nodes, reading, cause)
    } finally {
      busy = false
    }
  }

  const key = (i: PluginInstance) => `${i.plugin}/${i.channel}`

  async function toggleLogs(i: PluginInstance) {
    const k = key(i)
    if (k in logs) {
      delete logs[k]
      return
    }
    logs[k] = []
    try {
      logs[k] = (await api.pluginLogs(i.plugin, i.channel)).lines
    } catch (cause) {
      logs[k] = cause instanceof Error ? cause.message : String(cause)
    }
  }

  async function restart(i: PluginInstance) {
    restarting[key(i)] = true
    try {
      await api.pluginRestart(i.plugin, i.channel, node)
    } catch (cause) {
      error = peerFailure(store.nodes, node, cause)
    } finally {
      restarting[key(i)] = false
      await load()
    }
  }

  async function checkUpdate(plugin: PluginSummary) {
    acting[plugin.name] = 'update'
    delete notes[plugin.name]
    try {
      const offered = await api.pluginUpdate(plugin.name, channel, node)
      notes[plugin.name] = updateNote(offered)
      // A raised card is the row's pending build now.
      if (!offered.up_to_date) await load()
    } catch (cause) {
      notes[plugin.name] = updateFailure(plugin, cause)
    } finally {
      delete acting[plugin.name]
    }
  }

  async function rollback(plugin: PluginSummary) {
    confirming = null
    acting[plugin.name] = 'rollback'
    delete notes[plugin.name]
    try {
      const now = await api.pluginRollback(plugin.name, node)
      plugins = (plugins ?? []).map((p) => (p.name === plugin.name ? rolledBack(p, now) : p))
      notes[plugin.name] = rollbackNote(now)
      // The tools and rules shown are the active build's: read them again.
      await load()
    } catch (cause) {
      notes[plugin.name] = { kind: 'error', text: peerFailure(store.nodes, node, cause) }
    } finally {
      delete acting[plugin.name]
    }
  }

  function uptime(secs: number | null): string {
    if (secs === null) return ''
    if (secs < 60) return `up ${secs} s`
    if (secs < 3600) return `up ${Math.floor(secs / 60)} min`
    return `up ${Math.floor(secs / 3600)} h`
  }

  const word = {
    starting: 'Starting',
    ready: 'Ready',
    backing_off: 'Backing off',
    unhealthy: 'Unhealthy',
    stopped: 'Stopped',
  } as const

  const answer = { allow: 'Runs', ask: 'Asked', deny: 'Refused' } as const

  // Read again whenever the switcher picks another node.
  $effect(() => {
    void node
    plugins = null
    error = ''
    logs = {}
    notes = {}
    confirming = null
    untrack(() => void load())
  })
</script>

<Card
  id="plugins"
  title="Plugins"
  note="Plugins installed on the node, the channels each is offered on (its [[plugin]] channels and the credentials it declares decide), how each tool is answered by the signed policy and its [[plugin]] entry, and a process for each channel whose sessions used one. A process stops after its idle timeout, and an unhealthy one stays down until it is used again or restarted. Check for an update (it raises an update card, and nothing is installed until the card is allowed) and roll back to the previous version here, on this node or on a peer, with the operator's word for a peer. Install and remove with tracon plugin on the node itself."
>
  {#snippet actions()}
    {#if plugins?.length && (nodeDefault || channels.length)}
      <label class="pick to">
        cards to
        <select class="select" bind:value={channel} aria-label="Channel update cards go to">
          {#if nodeDefault}<option value="">the default channel ({nodeDefault})</option>{/if}
          {#each channels as c (c)}<option value={c}>{c}</option>{/each}
        </select>
      </label>
    {/if}
    <button class="lnk" onclick={() => void load()} disabled={busy}>{busy ? 'Loading…' : 'Refresh'}</button>
  {/snippet}
  {#if error}
    <p class="crit">{error}</p>
  {/if}
  {#if plugins?.length && noCardChannel}
    <p class="meta" data-no-card>{noCardChannel}</p>
  {/if}
  {#if !plugins}
    {#if !error}<p class="dim">Loading…</p>{/if}
  {:else if plugins.length === 0}
    <p class="dim">None installed. Add one with <code>tracon plugin add owner/repo</code>.</p>
  {:else}
    <ul class="plugins">
      {#each plugins as plugin (plugin.name)}
        {@const waiting = waitingCard(plugin)}
        {@const note = notes[plugin.name]}
        {@const inFlight = acting[plugin.name]}
        <li data-plugin={plugin.name}>
          <div class="line">
            <span class="name">{plugin.name} <span class="where">{plugin.active ? plugin.active.version : 'not active'} · {plugin.repo}</span></span>
          </div>
          <p class="meta">
            {#if plugin.previous}previous {plugin.previous.version}{:else}no previous version{/if}
          </p>
          {#if plugin.offered_on}
            <p class="meta" data-offered>
              {plugin.offered_on.length ? `Offered on ${plugin.offered_on.join(', ')}` : 'Offered on no channel'}
              {#if plugin.channels}· channels = [{plugin.channels.join(', ')}] in its [[plugin]] entry{/if}
            </p>
          {/if}
          <div class="acts">
            {#if note?.kind !== 'refused'}
              <button
                class="btn small"
                onclick={() => void checkUpdate(plugin)}
                disabled={!!inFlight || !!waiting || !!noCardChannel}
                title={noCardChannel || undefined}
              >
                {inFlight === 'update' ? 'Checking…' : 'Check for update'}
              </button>
            {/if}
            {#if plugin.previous && plugin.active}
              <button
                class="btn small"
                onclick={() => (confirming = plugin.name)}
                disabled={!!inFlight || !!waiting || confirming === plugin.name}
              >
                {inFlight === 'rollback' ? 'Rolling back…' : `Roll back to ${plugin.previous.version}`}
              </button>
            {/if}
            <!-- The navigation is this node's, on this device: a peer's
                 plugins are not pages here. Same list as General › Navigation. -->
            {#if !node && plugin.active?.ui}
              {#if hasPlugin(navigation.list, plugin.name)}
                <span class="in-nav">
                  <PluginIcon src={pluginIconUrl(plugin)} size={15} />
                  In navigation ·
                  <button class="lnk" type="button" onclick={() => navigation.removePlugin(plugin.name)}>Remove</button>
                </span>
              {:else}
                <button class="btn small add-nav" type="button" onclick={() => navigation.addPlugin(plugin.name)}>
                  <PluginIcon src={pluginIconUrl(plugin)} size={15} />
                  Add {plugin.active.ui_title || plugin.name} to navigation
                </button>
              {/if}
            {/if}
          </div>
          {#if confirming === plugin.name && plugin.previous && plugin.active}
            <div class="confirm" role="group" aria-label="Confirm the rollback">
              <span>
                Make {plugin.previous.version} active again in place of {plugin.active.version}? Both were approved, so no card is
                raised; its processes stop.
              </span>
              <span class="acts">
                <button class="btn small p" onclick={() => void rollback(plugin)} disabled={!!inFlight || !!waiting}>
                  Roll back to {plugin.previous.version}
                </button>
                <button class="btn small" onclick={() => (confirming = null)}>Cancel</button>
              </span>
            </div>
          {/if}
          {#if waiting}
            <p class="meta">
              An update card for {plugin.pending?.version} is waiting. <a href="/approvals/{waiting}">Open the card</a>
            </p>
          {:else if note?.kind === 'card'}
            <p class="meta">{note.text} <a href="/approvals/{note.approvalId}">Open the card</a></p>
          {/if}
          {#if note && note.kind !== 'card'}
            <p class={note.kind === 'error' || note.kind === 'refused' ? 'crit' : 'meta'} role="status">{note.text}</p>
          {/if}
          {#if plugin.tools?.length}
            <ul class="tools">
              {#each plugin.tools as tool (tool.name)}
                <li>
                  <code>{tool.name}</code>
                  <span class="chip {tool.decision}" title={tool.rule_id ?? 'no rule names it'}>{answer[tool.decision]}</span>
                </li>
              {/each}
            </ul>
          {/if}
          {#if plugin.instances.length === 0}
            <p class="meta">Not running on any channel.</p>
          {:else}
            <ul class="srows instances">
              {#each plugin.instances as instance (key(instance))}
                <li class="srow {instance.state === 'ready' ? '' : `tone-${instance.state === 'unhealthy' ? 'crit' : instance.state === 'stopped' ? 'dim' : 'run'}`}">
                  <div class="line">
                    <span>
                      {#if instance.state === 'ready'}<span class="dim">{word.ready} ·</span>{:else}<span class="chip {instance.state}">{word[instance.state]}</span>{/if}
                      {instance.channel}
                    </span>
                    <span class="acts">
                      {#if !node}
                        <button class="lnk" onclick={() => void toggleLogs(instance)}>
                          {key(instance) in logs ? 'Hide logs' : 'Logs'}
                        </button>
                      {/if}
                      <button class="lnk" onclick={() => void restart(instance)} disabled={restarting[key(instance)]}>
                        {restarting[key(instance)] ? 'Restarting…' : 'Restart'}
                      </button>
                    </span>
                  </div>
                  <p class="meta">
                    {#if instance.pid !== null}pid {instance.pid} · {uptime(instance.uptime_secs)} · {/if}
                    {instance.restarts} restart{instance.restarts === 1 ? '' : 's'}
                    {#if instance.backoff_ms !== null} · next try in {Math.ceil(instance.backoff_ms / 1000)} s{/if}
                  </p>
                  {#if instance.last_error}
                    <p class="crit">{instance.last_error}</p>
                  {/if}
                  {#if key(instance) in logs}
                    {@const shown = logs[key(instance)]}
                    {#if typeof shown === 'string'}
                      <p class="crit">{shown}</p>
                    {:else}
                      <pre>{shown.length ? shown.join('\n') : 'No output yet.'}</pre>
                    {/if}
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</Card>

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .plugins {
    display: grid;
    gap: 14px;
  }
  .plugins > li + li {
    border-top: 1px solid var(--rule);
    padding-top: 14px;
  }
  .instances {
    margin-top: 6px;
  }
  .instances > li {
    display: block;
  }
  .line {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    min-width: 0;
  }
  .name {
    font-weight: 600;
  }
  .where {
    font: 400 12px var(--mono);
    margin-left: 6px;
    color: var(--dim);
    overflow-wrap: anywhere;
    min-width: 0;
  }
  .acts {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .plugins > li > .acts {
    margin-top: 6px;
  }
  .confirm {
    display: grid;
    gap: 6px;
    margin-top: 6px;
    padding: 8px;
    border-radius: 4px;
    background: var(--s2);
  }
  .meta {
    margin: 2px 0 0;
    color: var(--ink2);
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
  .chip.unhealthy,
  .chip.deny {
    color: var(--crit);
  }
  /* The dot says what the word does. */
  .chip.unhealthy::before,
  .chip.deny::before {
    background: var(--crit);
  }
  .chip.backing_off,
  .chip.starting,
  .chip.ask {
    color: var(--wait);
  }
  .chip.backing_off::before,
  .chip.starting::before,
  .chip.ask::before {
    background: var(--wait);
  }
  .chip.stopped {
    color: var(--dim);
  }
  .chip.stopped::before {
    background: var(--dim);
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
  pre {
    margin: 6px 0 0;
    max-height: 320px;
    overflow: auto;
    font-size: 0.85em;
    background: var(--s2);
    padding: 8px;
    border-radius: 4px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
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
  .add-nav,
  .in-nav {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .in-nav {
    font-size: 13px;
    color: var(--ink2);
  }
</style>
