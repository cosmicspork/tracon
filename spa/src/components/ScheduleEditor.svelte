<script lang="ts">
  // Make or change a schedule: what each run is asked, when, and where. The
  // node keeping it decides; a refusal is shown in its words. The command
  // line under the form makes the same schedule from a terminal.
  import { api } from '../lib/api'
  import { cliForm, defaultWhen, localZone, ruleOf, whenOf, type WhenForm } from '../lib/schedules'
  import { store } from '../lib/store.svelte'
  import type { Schedule, ScheduleRule, ScheduleStart } from '../lib/types'

  let { schedule = null, ondone }: { schedule?: Schedule | null; ondone: () => void } = $props()

  // svelte-ignore state_referenced_locally
  const initial = schedule
  let name = $state(initial?.name ?? '')
  let prompt = $state(initial?.start.prompt ?? '')
  let repo = $state(initial?.start.repo_path ?? '')
  let model = $state(initial?.start.model ?? '')
  let phase = $state<'plan' | 'execute'>(initial?.start.phase ?? 'execute')
  let budget = $state(initial?.start.budget_tokens ? String(initial.start.budget_tokens) : '')
  let channel = $state(initial?.channel ?? store.node?.default_channel ?? 'personal')
  let node = $state(initial?.node_id ?? store.node?.id ?? '')
  let when = $state<WhenForm>(
    initial
      ? whenOf(initial.rule, initial.overlap)
      : { ...defaultWhen(), mode: 'repeat', tz: localZone() },
  )
  let pauseAfter = $state(initial?.pause_after ? String(initial.pause_after) : '')
  let keepSandbox = $state(initial?.keep_sandbox ?? false)
  let busy = $state(false)
  let error = $state<string | null>(null)
  let confirming = $state(false)

  const channels = $derived(store.channels.filter((c) => !c.archived).map((c) => c.name))
  const nodes = $derived(store.nodes.filter((n) => n.is_self || n.reachable))
  const rule = $derived(ruleOf(when))
  const start = $derived<ScheduleStart>({
    prompt,
    repo_path: repo.trim(),
    ...(model.trim() ? { model: model.trim() } : {}),
    phase,
    ...(Number(budget) > 0 ? { budget_tokens: Number(budget) } : {}),
  })
  const nodeName = $derived(store.nodes.find((n) => n.id === node)?.name)
  const cli = $derived(
    typeof rule === 'string'
      ? ''
      : cliForm(
          {
            rule,
            start,
            channel,
            overlap: when.overlap,
            pause_after: Number(pauseAfter) || null,
            keep_sandbox: keepSandbox,
          },
          node && node !== store.node?.id ? nodeName : undefined,
        ),
  )

  async function save() {
    if (typeof rule === 'string') {
      error = rule
      return
    }
    busy = true
    error = null
    try {
      const pause = Number(pauseAfter) || 0
      if (schedule) {
        await api.updateSchedule(schedule.id, {
          name,
          channel,
          start: { ...start, model: start.model ?? null, budget_tokens: start.budget_tokens ?? null },
          rule: rule as ScheduleRule,
          overlap: when.overlap,
          pause_after: pause || null,
          keep_sandbox: keepSandbox,
        })
      } else {
        await api.createSchedule({
          channel,
          ...(name.trim() ? { name: name.trim() } : {}),
          start,
          rule,
          overlap: when.overlap,
          ...(pause ? { pause_after: pause } : {}),
          ...(keepSandbox ? { keep_sandbox: true } : {}),
          ...(node && node !== store.node?.id ? { node_id: node } : {}),
        })
      }
      await store.refreshSchedules()
      ondone()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }

  async function remove() {
    if (!schedule) return
    busy = true
    error = null
    try {
      await api.deleteSchedule(schedule.id)
      await store.refreshSchedules()
      ondone()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
      confirming = false
    }
  }
</script>

<div class="sched">
  <h2>
    {schedule ? schedule.name : 'New schedule'}
    {#if schedule}<small>kept on {schedule.node_name ?? 'this node'}</small>{/if}
  </h2>
  <label class="entry wide"><span>Name</span><input class="in" bind:value={name} placeholder="the prompt's first line" /></label>
  <label class="entry wide"
    ><span>What each run is asked</span><textarea class="in" rows="3" bind:value={prompt}></textarea></label
  >
  <div class="grid">
    <label class="entry"
      ><span>Runs</span><select class="in" bind:value={when.mode}
        ><option value="repeat">on a repeat</option><option value="once">once</option></select
      ></label
    >
    {#if when.mode === 'once'}
      <label class="entry"><span>At</span><input class="in" type="datetime-local" bind:value={when.once} /></label>
    {:else}
      <label class="entry"
        ><span>Every</span><select class="in" bind:value={when.unit}
          ><option value="day">day</option><option value="weekday">weekday</option><option value="week">week</option
          ><option value="hour">hour</option></select
        ></label
      >
      {#if when.unit === 'week'}
        <label class="entry"
          ><span>On</span><select class="in" bind:value={when.on}>
            {#each ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'] as d (d)}<option value={d}>{d}</option>{/each}
          </select></label
        >
      {/if}
      <label class="entry"
        ><span>{when.unit === 'hour' ? 'Minute past' : 'At'}</span><input
          class="in"
          bind:value={when.at}
          placeholder={when.unit === 'hour' ? '00' : 'HH:MM'}
        /></label
      >
      <label class="entry"><span>Time zone</span><input class="in" bind:value={when.tz} /></label>
    {/if}
    <label class="entry"
      ><span>While a run waits on you</span><select class="in" bind:value={keepSandbox}
        ><option value={false}>give its sandbox back</option><option value={true}>keep its sandbox</option></select
      ></label
    >
    <label class="entry"
      ><span>If the last run is still going</span><select class="in" bind:value={when.overlap}
        ><option value="skip">skip this one</option><option value="start">start anyway</option></select
      ></label
    >
  </div>
  <div class="grid">
    <label class="entry"
      ><span>Node</span><select class="in" bind:value={node} disabled={!!schedule}>
        {#each nodes as n (n.id)}<option value={n.id}>{n.name}{n.is_self ? ' · this node' : ''}</option>{/each}
      </select></label
    >
    <label class="entry"
      ><span>Channel</span><select class="in" bind:value={channel}>
        {#each channels as c (c)}<option value={c}>{c}</option>{/each}
      </select></label
    >
    <label class="entry"><span>Repository</span><input class="in" bind:value={repo} placeholder="github.com/owner/name" /></label>
    <label class="entry"
      ><span>Mode</span><select class="in" bind:value={phase}
        ><option value="execute">execute</option><option value="plan">plan first</option></select
      ></label
    >
    <label class="entry"><span>Model</span><input class="in" bind:value={model} placeholder="the channel's" /></label>
    <label class="entry"
      ><span>Budget each run</span><input class="in" bind:value={budget} inputmode="numeric" placeholder="the node's" /></label
    >
    <label class="entry"
      ><span>Pause after failed runs in a row</span><input
        class="in"
        bind:value={pauseAfter}
        inputmode="numeric"
        placeholder="never"
      /></label
    >
  </div>
  {#if error}<p class="note crit" role="alert">{error}</p>{/if}
  <div class="inline">
    <button class="btn p" disabled={busy} onclick={save}>{schedule ? 'Save' : 'Save schedule'}</button>
    <button class="lnk" disabled={busy} onclick={ondone}>Cancel</button>
    <span class="gap"></span>
    {#if schedule}
      {#if confirming}
        <button class="lnk d" disabled={busy} onclick={remove}>Delete it</button>
        <button class="lnk" onclick={() => (confirming = false)}>Keep it</button>
      {:else}
        <button class="lnk d" disabled={busy} onclick={() => (confirming = true)}>Delete schedule</button>
      {/if}
    {/if}
  </div>
  {#if cli}<p class="mono cli">{cli}</p>{/if}
</div>

<style>
  .sched {
    display: flex;
    flex-direction: column;
    gap: 12px;
    background: var(--s1);
    border-radius: 8px;
    padding: 16px;
  }
  h2 {
    font: 600 15px var(--sans);
    margin: 0;
  }
  h2 small {
    font: 12px var(--mono);
    color: var(--ink2);
    margin-left: 8px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    gap: 12px;
  }
  .entry {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .entry span {
    font: 12px var(--sans);
    color: var(--ink2);
  }
  textarea.in {
    font-family: var(--sans);
    resize: vertical;
  }
  .inline {
    display: flex;
    gap: 14px;
    align-items: center;
    flex-wrap: wrap;
  }
  .gap {
    flex: 1;
  }
  .cli {
    white-space: normal;
    word-break: break-word;
    font: 12px var(--mono);
    color: var(--ink2);
    margin: 0;
  }
</style>
