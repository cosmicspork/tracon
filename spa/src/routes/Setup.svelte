<script lang="ts">
  import { Banner, Empty } from '@tracon/ui/svelte'
  import { onMount } from 'svelte'
  import { ICON } from '../lib/icons'
  import {
    blocked,
    canRestartNode,
    installCli,
    installService,
    openNode,
    restartNode,
    setupStatus,
    setupSteps,
    type SetupStatus,
  } from '../lib/desktop-setup'

  let status = $state<SetupStatus | null>(null)
  let busy = $state<'service' | 'cli' | 'restart' | null>(null)
  let error = $state<string | null>(null)

  const steps = $derived(status ? setupSteps(status) : [])
  const stuck = $derived(blocked(steps))
  // The first step not done is the one to do now; it alone carries the
  // primary action, and Open tracon does once every step is done.
  const current = $derived(steps.findIndex((s) => !s.done))

  const message = (e: unknown) => (e instanceof Error ? e.message : String(e))

  // One look at a time: a slow `container system status` must not let the
  // timer stack another on top of it.
  let refreshing = false

  async function refresh() {
    if (refreshing) return
    refreshing = true
    error = null
    try {
      status = await setupStatus()
    } catch (e) {
      error = message(e)
    } finally {
      refreshing = false
    }
  }

  async function run(what: 'service' | 'cli' | 'restart', f: () => Promise<SetupStatus>) {
    busy = what
    error = null
    try {
      status = await f()
    } catch (e) {
      error = message(e)
    } finally {
      busy = null
    }
  }

  onMount(() => {
    refresh()
    const timer = setInterval(() => {
      if (busy === null) refresh()
    }, 3000)
    return () => clearInterval(timer)
  })
</script>

<main>
  <h1 class="h4">tracon <b>Installs, updates and opens the background node.</b></h1>

  {#if status === null && !error}
    <Empty loading>Looking at this machine…</Empty>
  {:else if status !== null}
    <section class="card">
      <ol class="steps">
        {#each steps as s, i (s.id)}
          {@const failing = !s.done && !!s.reason}
          <li class="step" class:done={s.done} class:bad={failing} class:now={i === current && !failing}>
            <span class="si" aria-hidden="true">{#if s.done}{ICON.passed}{:else if failing}{ICON.failed}{:else}<span class="sn">{i + 1}</span>{/if}</span>
            <span class="tx">
              <span class="st">{s.title}</span>
              <span class="sd">{#each s.detail.split('`') as part, n (n)}{#if n % 2}<code>{part}</code>{:else}{part}{/if}{/each}</span>
              {#if s.reason}
                <code class="cmd reason">{s.reason}</code>
              {/if}
              {#if s.command}
                <code class="cmd">{s.command}</code>
              {/if}
              {#if s.href}
                <a class="lnk" href={s.href} target="_blank" rel="noreferrer">{s.hrefLabel ?? s.href}</a>
              {/if}
              {#if s.id === 'services' && !s.done}
                <button class="btn" disabled={busy !== null} onclick={() => refresh()}>Retry detection</button>
              {/if}
              {#if s.id === 'service' && (canRestartNode(status) || (!s.done && status.owner !== 'foreign'))}
                <span class="row">
                  {#if canRestartNode(status)}
                    <button class="btn" class:p={i === current} disabled={busy !== null} onclick={() => run('restart', restartNode)}>
                      {busy === 'restart' ? 'Restarting…' : 'Restart node'}
                    </button>
                  {/if}
                  {#if !s.done && status.owner !== 'foreign'}
                    <button class="btn" class:p={i === current && !status.service_installed} disabled={busy !== null || stuck} onclick={() => run('service', installService)}>
                      {busy === 'service' ? 'Installing…' : status.service_installed ? 'Reinstall and start' : 'Install and start'}
                    </button>
                  {/if}
                </span>
              {:else if s.id === 'cli' && status.cli_version !== status.sidecar_version}
                <button class="btn" class:p={i === current} disabled={busy !== null} onclick={() => run('cli', installCli)}>
                  {busy === 'cli' ? 'Installing…' : 'Install'}
                </button>
              {/if}
            </span>
          </li>
        {/each}
      </ol>
    </section>
  {/if}

  {#if error}
    <Banner tone="crit" icon={ICON.failed}>{error}</Banner>
  {/if}

  {#if status && status.owner !== 'none'}
    <div class="row">
      <button class="btn" class:p={current === -1} onclick={() => openNode()}>Open tracon</button>
    </div>
  {/if}
</main>

<style>
  main {
    max-width: 560px;
    margin: 56px auto;
    padding: 0 20px;
    display: grid;
    gap: 16px;
  }
  main > .h4 {
    margin: 0;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px 14px;
    align-items: center;
  }
  .tx code.cmd {
    font: 12px var(--mono);
    background: var(--s2);
    color: var(--ink);
    padding: 4px 6px;
    border-radius: 3px;
    user-select: all;
    overflow-wrap: anywhere;
  }
  .tx code.reason {
    color: var(--crit);
  }
</style>
