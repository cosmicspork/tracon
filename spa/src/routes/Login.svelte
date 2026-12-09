<script lang="ts">
  import { isTauri } from '@tauri-apps/api/core'
  import { Banner } from '@tracon/ui/svelte'

  import DeviceCode from '../components/DeviceCode.svelte'
  import QrScanner from '../components/QrScanner.svelte'
  import { admin } from '../lib/admin'
  import { ICON } from '../lib/icons'
  import { api, ApiError } from '../lib/api'
  import { approving as shown, openApproval } from '../lib/approving.svelte'
  import { insecureContext, meshSignInNext, takeToken } from '../lib/auth'
  import { DeviceCancelled, deviceProblem, pollForApproval, type DeviceStart } from '../lib/device'
  import { canScan, scanEnvironment, type ScanResult } from '../lib/scan'
  import { store } from '../lib/store.svelte'

  let token = $state('')
  let busy = $state(false)
  let error = $state<string | null>(null)

  // The cookie is Secure: over plain http off this machine the exchange would
  // succeed and the cookie silently vanish, looping back here. Say so instead.
  const insecure = insecureContext(location.protocol, location.hostname)

  // The mesh's home, where one sign-in serves every node: offered first
  // when this node knows it.
  let homeSignIn = $state<string | null>(null)
  let homeDown = $state(false)
  $effect(() => {
    admin
      .access()
      .then((a) => {
        homeSignIn = a.home_sign_in ?? null
        homeDown = a.home_reachable === false
      })
      .catch(() => {})
  })

  // Signed in here at home on the way to signing in on another node: carry on
  // there (`/auth/mesh/sign-in`).
  function carryOn() {
    const next = meshSignInNext(location.search)
    if (next) location.assign(next)
  }

  async function signIn(t: string) {
    busy = true
    error = null
    try {
      await store.signIn(t)
      carryOn()
      token = ''
    } catch (err) {
      error =
        err instanceof ApiError
          ? err.message
          : 'the node did not answer; check that it is still running'
    } finally {
      busy = false
    }
  }

  // A scanned login QR left its token in the stash; spend it. Runs once —
  // the stash empties on take, so a failure falls back to the form.
  $effect(() => {
    const t = takeToken()
    if (t && !insecure) void signIn(t)
  })

  // Signing in by approval: a browser already signed in to this node (with a
  // passkey) approves this one. The desktop app's way in to a remote node,
  // and any browser's that has no token to hand.
  const desktop = typeof window !== 'undefined' && isTauri()
  const approving = $derived(shown.id !== null)

  // A sign-in QR read in the app: its token goes straight to the exchange,
  // never into the address, history or storage. An approval's code read
  // before signing in is held and shown once signed in.
  const scannable = canScan(scanEnvironment(desktop))
  function scanned(r: ScanResult) {
    if (r.kind === 'login') void signIn(r.token)
    else if (r.kind === 'approve') openApproval(r.id)
  }
  let device = $state<DeviceStart | null>(null)
  let deviceError = $state<string | null>(null)
  let asking = $state(false)
  let abort: AbortController | null = null

  async function signInElsewhere() {
    if (asking || device) return
    asking = true
    deviceError = null
    abort = new AbortController()
    const signal = abort.signal
    try {
      const started = await api.deviceSignIn()
      device = started
      await pollForApproval(started, (code) => api.deviceToken(code), { signal })
      device = null
      store.signedIn()
      carryOn()
    } catch (err) {
      device = null
      if (!(err instanceof DeviceCancelled)) deviceError = deviceProblem(err)
    } finally {
      asking = false
      abort = null
    }
  }

  function stopAsking() {
    abort?.abort()
  }

  // Signed in some other way, or gone: stop polling.
  $effect(() => () => abort?.abort())

  async function submit(e: SubmitEvent) {
    e.preventDefault()
    if (!token.trim() || busy) return
    await signIn(token.trim())
  }
</script>

<main>
  <form class="card on-s1" onsubmit={submit}>
    <h1 class="h4">tracon</h1>
    {#if approving}
      <p class="ink">Sign in to see the request you were sent here to approve.</p>
    {/if}
    {#if homeSignIn}
      <a class="btn p" href={homeSignIn}>Sign in at home</a>
      {#if homeDown}
        <Banner tone="dim" icon={ICON.warning} data-testid="home-unreachable">This node cannot reach the mesh's home right now, so signing in there may not work. A session you already have keeps working. Use this node's own sign-in below.</Banner>
      {:else}
        <p class="ink">One sign-in at the mesh's home works on every node. Or use this node's own:</p>
      {/if}
    {/if}
    <p>
      Remote access needs the operator token: <code>tracon auth issue</code> on the node.
    </p>
    {#if insecure}
      <Banner tone="crit" icon={ICON.failed}>Plain HTTP can't keep the login cookie. Use HTTPS.</Banner>
    {/if}
    <label class="field">
      <span>Operator token</span>
      <!-- svelte-ignore a11y_autofocus -->
      <input
        class="input mono"
        type="password"
        bind:value={token}
        placeholder="trc1.…"
        autocomplete="current-password"
        autocapitalize="off"
        autocorrect="off"
        spellcheck="false"
        autofocus
        disabled={busy}
      />
      {#if error}<small class="note crit">{error}</small>{/if}
      <small>Exchanged for a cookie; the token isn't stored.</small>
    </label>
    <button class="btn" class:p={!homeSignIn} type="submit" disabled={busy || !token.trim()}>{busy ? 'Checking…' : 'Log in'}</button>
    {#if scannable && !insecure}
      <QrScanner label="Scan a sign-in QR" accept={['login', 'approve']} onresult={scanned} />
    {/if}
    {#if !approving}
      <div class="or">
        {#if device}
          <DeviceCode start={device} {desktop} />
          <button class="lnk" type="button" onclick={stopAsking}>Cancel</button>
        {:else}
          <p>Or approve from a signed-in browser.</p>
          <button class="btn" type="button" onclick={() => void signInElsewhere()} disabled={asking} data-testid="device-sign-in">
            {asking ? 'Asking…' : 'Sign in from another browser'}
          </button>
        {/if}
        {#if deviceError}<p class="note crit" data-testid="device-sign-in-problem">{deviceError}</p>{/if}
      </div>
    {/if}
  </form>
</main>

<style>
  main {
    min-height: 100dvh;
    display: grid;
    place-items: center;
    padding: 24px;
  }
  form {
    display: grid;
    gap: 12px;
    width: min(380px, 100%);
  }
  form > .h4 {
    margin: 0;
  }
  form p {
    margin: 0;
    color: var(--ink2);
    font-size: 13.5px;
    line-height: 1.5;
  }
  form p.ink {
    color: var(--ink);
  }
  form p.note {
    font: 12.5px var(--mono);
  }
  form code {
    font: 12.5px var(--mono);
    color: var(--ink);
  }
  form > .btn {
    justify-self: stretch;
    text-align: center;
  }
  .or {
    display: grid;
    gap: 10px;
    border-top: 1px dashed var(--rule);
    padding-top: 12px;
  }
  .or > .btn {
    justify-self: stretch;
  }
  .or > .lnk {
    justify-self: start;
  }
</style>
