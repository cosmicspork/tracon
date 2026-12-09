<script lang="ts">
  import { Card, Toggle } from '@tracon/ui/svelte'
  // A subscription belongs to this browser and the node serving this interface.
  // Shared channel delivery belongs in Settings > Channels, never in this device list.
  import { onMount } from 'svelte'
  import { isTauri } from '@tauri-apps/api/core'
  import { api } from '../lib/api'
  import { formatAge } from '../lib/format'
  import { clock } from '../lib/clock.svelte'
  import * as push from '../lib/push'
  import { store } from '../lib/store.svelte'
  import type { PushDevice } from '../lib/types'

  let devices = $state<PushDevice[]>([])
  let notSending = $state<string | null>(null)
  let on = $state(false)
  let busy = $state(false)
  let note = $state('')
  let failed = $state(false)
  let testNote = $state('')
  const supported = push.supported()
  const needsInstall = push.needsInstall()
  const desktop = isTauri()
  const servingNode = $derived(store.node?.name ?? 'the serving node')

  async function refresh() {
    try {
      const [sub, list] = await Promise.all([push.current(), api.pushDevices()])
      on = !!sub
      devices = list.devices
      notSending = list.not_sending ?? null
    } catch {
      devices = []
    }
  }

  async function act(f: () => Promise<unknown>, done: string | (() => string) = '') {
    busy = true
    note = ''
    failed = false
    try {
      await f()
      note = typeof done === 'function' ? done() : done
    } catch (e) {
      failed = true
      note = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
      await refresh()
    }
  }

  // `checked={on}` only writes to the box when `on` changes. A failed
  // enrolment leaves `on` false, so the tick the click put there would stay;
  // drawing the switch again takes it back, and the note says why.
  let drawn = $state(0)
  async function toggle() {
    await act(() => (on ? push.disable() : push.enable()), on ? '' : 'On. Tests confirm the push service accepted it.')
    drawn++
  }
  function deviceTone(d: PushDevice) {
    if (d.fail_count > 0) return 'crit'
    if (!d.last_ok_ms) return 'wait'
    return 'ok'
  }
  const test = () =>
    act(async () => {
      const result = await api.testPush()
      if (result.not_sending) throw new Error(`Nothing was sent: ${result.not_sending}`)
      const attempts = result.sent
      const accepted = attempts.filter((attempt) => attempt.service_accepted)
      if (!accepted.length) {
        throw new Error(`The push service did not accept a request: ${attempts.map((attempt) => attempt.outcome).join(', ') || 'no registered devices'}`)
      }
      const refused = attempts.length - accepted.length
      testNote = `Push service accepted ${accepted.length} request${accepted.length === 1 ? '' : 's'}${refused ? `; ${refused} ${refused === 1 ? 'was' : 'were'} not accepted` : ''}. Phone display and person receipt are not confirmed; check the device directly.`
    }, () => testNote)
  const forget = (d: PushDevice) => act(() => api.deletePushSubscription(d.id))

  onMount(() => {
    void refresh()
  })
</script>

<Card title="This device" note="This browser only.">
  {#if desktop}
    <p class="dim">The desktop app uses this device’s tray. Browser push subscriptions are managed by the serving node.</p>
  {:else if !supported}
    <p class="dim">Push is not available in this browser.{#if needsInstall} On iOS, add tracon to the Home Screen first.{/if}</p>
  {:else}
    <div class="toggles">
      {#key drawn}
        <Toggle checked={on} disabled={busy} title={`Push from ${servingNode} to this device`} onchange={toggle} />
      {/key}
    </div>
    {#if on}
      <div class="form-acts"><button class="lnk" onclick={test} disabled={busy}>Send a test</button></div>
    {/if}
  {/if}
  {#if notSending}<p class="note crit">{servingNode} sends no pushes: {notSending}</p>{/if}
  {#if note}<p class="note" class:crit={failed}>{note}</p>{/if}
</Card>

<Card title="Registered devices" scope={servingNode} note={`Push subscriptions on ${servingNode}. Forgetting one stops only that device.`}>
  {#if devices.length}
    <ul class="srows devs">
      {#each devices as d (d.id)}
        <li class="srow tone-{deviceTone(d)}" class:mine={d.mine}>
          <span class="grow nm ua">{d.user_agent ?? 'unknown browser'}{#if d.mine}{' '}<span class="tag">this browser</span>{:else if d.local}{' '}<span class="tag">this machine</span>{/if}</span>
          <span class="dim">
            {#if d.last_ok_ms}service accepted {formatAge(d.last_ok_ms, clock.now)} ago{:else}no accepted push yet{/if}{#if d.fail_count}{' · '}{d.fail_count} failing{/if}
          </span>
          <span class="ra"><button class="lnk d" onclick={() => forget(d)} disabled={busy}>Forget</button></span>
          {#if d.last_error}
            <span class="body err">last failed{#if d.last_error_ms}{' '}{formatAge(d.last_error_ms, clock.now)} ago{/if}: {d.last_error}</span>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <div class="empty">No devices are registered.</div>
  {/if}
</Card>

<style>
  .devs {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .devs .ua {
    font: 12.5px var(--mono);
    color: var(--ink2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .devs .mine .ua {
    color: var(--ink);
  }
  .devs .err {
    flex-basis: 100%;
    font: 12.5px var(--mono);
    color: var(--crit);
    overflow-wrap: anywhere;
  }
  .dim {
    margin: 0;
    font: 12.5px var(--mono);
    color: var(--dim);
  }
</style>
