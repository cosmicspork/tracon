<script lang="ts">
  // A channel record waiting for you on this node, which holds the operator
  // key (#1655): a repository setup a node without the key changed or that
  // nodes hold differently, or a channel setting (skill, instructions, agent,
  // grant) nodes held differently. Until you choose, the node that changed it
  // keeps running the channel's current one. The choices are Settings' own:
  // keep the channel's, keep a node's, or decline a node's change, each the
  // same admin action, confirmed with a passkey off the node's machine.
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { repoSetupLine, settingLine, settingName } from '../lib/channelSettings'
  import { nodeDisplayName } from '../lib/names'
  import { store } from '../lib/store.svelte'
  import type { RepoWaiting, WaitingChannelSetting } from '../lib/types'

  let {
    repo = null,
    setting = null,
    done,
  }: { repo?: RepoWaiting | null; setting?: WaitingChannelSetting | null; done?: () => void } = $props()

  const nodeName = (id: string) => nodeDisplayName(store.nodes, id)
  const received = $derived(Math.max(0, ...(repo ?? setting)!.proposals.map((p) => p.received_ms)))
  /** The channel a repository's choice is signed for: its record's, else the first a node named. */
  const channel = $derived(
    repo ? (repo.record?.channel ?? repo.proposals.find((p) => p.channel)?.channel ?? null) : (setting?.channel ?? null),
  )
  let busy = $state(false)
  let error = $state<string | null>(null)

  async function run(action: () => Promise<unknown>) {
    busy = true
    error = null
    try {
      await action()
      done?.()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }
  const keepRepo = (from: string | null) =>
    run(() => api.resolveRepoWaiting({ repo: repo!.repo, from, channel: channel ?? '' }))
  const declineRepo = (from: string) => run(() => api.declineRepoWaiting({ repo: repo!.repo, from }))
  const keepSetting = (from: string | null) =>
    run(() => api.resolveChannelSetting({ channel: setting!.channel, key: setting!.key, from }))
</script>

<div class="line qrow gutter tone-wait">
  <span class="age" title={new Date(received).toLocaleString()}>{formatAge(received, clock.now)}</span>
  <span class="gi" aria-hidden="true">{ICON.warning}</span>
  <span class="body">
    {#if repo}
      <span class="ti"><em>Repository setup</em><code>{repo.repo}</code></span>
      <span class="qrow-meta">
        {#if channel}<span class="chip">{channel}</span>{/if}
        <span class="why">{repo.why}</span>
        <a class="lnk" href="/settings#repositories">open in Settings</a>
      </span>
      <span class="options">
        {#if repo.record}
          <span class="option">
            <span>The channel's ({repo.record.channel}): {repo.record.removed ? 'removed' : repoSetupLine(repo.record.entry)}</span>
            <button class="lnk" disabled={busy} onclick={() => keepRepo(null)}>Keep</button>
          </span>
        {/if}
        {#each repo.proposals as p (`${p.edit ? 'edit' : 'entry'}:${p.node}`)}
          <span class="option">
            <span
              >{p.edit ? 'Changed on' : 'From'} {nodeName(p.node)}: {p.removed ? 'removed' : repoSetupLine(p.entry)}
              <small>· {formatAge(p.received_ms, clock.now)} ago</small></span
            >
            <button class="lnk" disabled={busy || !channel} onclick={() => keepRepo(p.node)}>{p.edit ? 'Confirm' : 'Keep'}</button>
            <button class="lnk d" disabled={busy} onclick={() => declineRepo(p.node)}>Decline</button>
          </span>
        {/each}
      </span>
    {:else if setting}
      <span class="ti"><em>Channel setting</em><code>{settingName(setting.key)}</code></span>
      <span class="qrow-meta">
        <span class="chip">{setting.channel}</span>
        <span class="why">{setting.why}</span>
        <a class="lnk" href="/settings#channels">open in Settings</a>
      </span>
      <span class="options">
        {#if setting.record}
          <span class="option">
            <span>The channel's: {setting.record.removed ? 'removed' : settingLine(setting.kind, setting.record.value)}</span>
            <button class="lnk" disabled={busy} onclick={() => keepSetting(null)}>Keep</button>
          </span>
        {/if}
        {#each setting.proposals as p (p.node)}
          <span class="option">
            <span
              >From {nodeName(p.node)}: {settingLine(setting.kind, p.value)} <small>· {formatAge(p.received_ms, clock.now)} ago</small></span
            >
            <button class="lnk" disabled={busy} onclick={() => keepSetting(p.node)}>Keep</button>
          </span>
        {/each}
      </span>
    {/if}
    {#if error}<span class="fail">{error}</span>{/if}
  </span>
</div>

<style>
  .line {
    display: grid;
    grid-template-columns: 52px 22px minmax(0, 1fr);
    column-gap: 10px;
    align-items: start;
    padding: 10px 14px 10px 14px;
  }
  .age {
    font: 12px var(--mono);
    color: var(--dim);
    padding-top: 2px;
    white-space: nowrap;
  }
  .gi {
    font: 14px/20px var(--mono);
    text-align: center;
    color: var(--wait);
  }
  .body {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .ti {
    overflow-wrap: anywhere;
  }
  .ti em {
    margin-right: 8px;
    color: var(--wait);
  }
  .why {
    color: var(--ink2);
  }
  .options {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 2px;
  }
  .option {
    display: flex;
    gap: 8px 14px;
    align-items: baseline;
    flex-wrap: wrap;
    background: var(--s3);
    padding: 6px 10px;
    font-size: 12.5px;
  }
  .option > span:first-child {
    flex: 1 1 260px;
    min-width: 0;
  }
  .option small {
    color: var(--dim);
  }
  .d {
    color: var(--crit);
  }
  .fail {
    color: var(--crit);
    font: 12px var(--mono);
  }
  @media (max-width: 700px) {
    .line {
      grid-template-columns: 40px 18px minmax(0, 1fr);
      padding: 10px 10px;
    }
  }
</style>
