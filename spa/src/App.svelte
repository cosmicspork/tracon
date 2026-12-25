<script lang="ts">
  import Review from './routes/Review.svelte'
  import Approval from './routes/Approval.svelte'
  import IssueDraft from './routes/IssueDraft.svelte'
  import Doc from './routes/Doc.svelte'
  import DocPreview from './routes/DocPreview.svelte'
  import Docs from './routes/Docs.svelte'
  import Memories from './routes/Memories.svelte'
  import Schedules from './routes/Schedules.svelte'
  import Plugin from './routes/Plugin.svelte'
  import Plugins from './routes/Plugins.svelte'
  import Metrics from './routes/Metrics.svelte'
  import Work from './routes/Work.svelte'
  import WorkItem from './routes/WorkItem.svelte'
  import Promotion from './routes/Promotion.svelte'
  import Home from './routes/Home.svelte'
  import More from './routes/More.svelte'
  import Sessions from './routes/Sessions.svelte'
  import Reviews from './routes/Reviews.svelte'
  import Settings from './routes/Settings.svelte'
  import Session from './routes/Session.svelte'
  import Enroll from './routes/Enroll.svelte'
  import Login from './routes/Login.svelte'
  import DeviceApproval from './routes/DeviceApproval.svelte'
  import HomeConfirm from './routes/HomeConfirm.svelte'
  import { homeConfirmFromHash } from './lib/homeConfirm'
  import { closeHomeConfirm, homeConfirming, openHomeConfirm } from './lib/homeConfirming.svelte'
  import PasskeyOffer from './components/PasskeyOffer.svelte'
  import StepUpPrompt from './components/StepUpPrompt.svelte'
  import StatusStrip from './components/StatusStrip.svelte'
  import OutcomeToasts from './components/OutcomeToasts.svelte'
  import { attention } from './lib/attention'
  import { showWaiting } from './lib/badge'
  import { stashToken, tokenFromHash } from './lib/auth'
  import { approving, closeApproval, openApproval } from './lib/approving.svelte'
  import { approvalFromHash } from './lib/device'
  import { clock } from './lib/clock.svelte'
  import { servingBanner } from './lib/nodes'
  import { hubLight, nodeLight, runningHere } from './lib/railStatus'
  import { providerCardHref, providerLabel, signInsNeeded } from './lib/providers'
  import { restartBanner } from './lib/restart'
  import { statusLines as linesFor } from './lib/statusStrip'
  import { router } from './lib/router.svelte'
  import { nameLookup, screenFor } from './lib/routes'
  import NameLookup from './components/NameLookup.svelte'
  import NavIcon from './components/NavIcon.svelte'
  import { activeKey, drawNav, linkAttrs, petals, type Petal } from './lib/nav'
  import { Bloom } from '@tracon/ui/svelte'
  import { markSide } from './lib/markSide.svelte'
  import { navigation } from './lib/navigation.svelte'
  import { store } from './lib/store.svelte'
  import { surface } from './lib/surface.svelte'
  import { staleInterface, versionLabel } from './lib/version'

  // A login QR lands with the token in the fragment. Stash it and strip the
  // address bar before anything else renders; if this browser is already
  // logged in the stash is simply never spent.
  {
    const t = tokenFromHash(location.hash)
    if (t) {
      stashToken(t)
      history.replaceState(null, '', location.pathname + location.search)
    }
  }
  // A device approval's address (`#approve=<id>`), opened from a window that
  // cannot make a passkey: the same treatment. Held through a login, then
  // shown in place of the interface until it is decided or closed. A code
  // scanned in the app opens one the same way (`lib/approving.svelte.ts`).
  {
    const a = approvalFromHash(location.hash)
    if (a) {
      openApproval(a)
      history.replaceState(null, '', location.pathname + location.search)
    }
  }
  // Another node asking home to confirm one of its admin actions
  // (`lib/homeConfirm.ts`): held through a sign-in here, then shown in place
  // of the interface.
  {
    const ask = homeConfirmFromHash(location.hash)
    if (ask) {
      openHomeConfirm(ask)
      history.replaceState(null, '', location.pathname + location.search)
    }
  }
  // An approval link opened in a tab already showing the interface changes
  // only the fragment, so nothing above runs again.
  window.addEventListener('hashchange', () => {
    const a = approvalFromHash(location.hash)
    if (!a) return
    openApproval(a)
    history.replaceState(history.state, '', location.pathname + location.search)
  })

  router.start()
  surface.start()
  store.connect()

  let collapsed = $state(false)
  try {
    collapsed = localStorage.getItem('tracon-rail') === 'narrow'
  } catch {
    /* blocked storage */
  }
  function toggleRail() {
    collapsed = !collapsed
    try {
      localStorage.setItem('tracon-rail', collapsed ? 'narrow' : 'wide')
    } catch {
      /* blocked storage */
    }
  }

  // Actionable human decisions only. A review the agent is revising and a
  // publication in flight are still on the home, in their own lanes; counting
  // them here would make the badge a number nobody can act on.
  const waiting = $derived(
    attention({
      questions: store.questions,
      permissions: store.queue.waiting,
      reviews: store.queue.reviews,
      issues: store.issues,
      promotions: store.queue.promotions,
      schedules: store.schedules,
      pins: store.pins,
      records: store.records,
      transfers: store.transfers,
      sessions: store.queue.running,
      nodes: store.nodes,
      mesh: store.mesh,
      now: clock.now,
    }).count,
  )
  // The same count on the tab, the favicon, the installed app's icon and the
  // desktop app's Dock and tray (lib/badge.ts).
  $effect(() => showWaiting(waiting))
  const screen = $derived(screenFor(router.path))
  /** A record address that carries a name: resolved before the screen opens. */
  const lookup = $derived(nameLookup(router.path, router.search, router.hash))
  // The navigation is the operator's list for this node (lib/nav.ts), the
  // same on the rail, the phone bar and More.
  $effect(() => navigation.use(store.node?.id))
  const drawn = $derived(drawNav(navigation.list, navigation.plugins, navigation.links))
  /** Which entry the screen belongs to. Enrolling a node is part of Settings. */
  const nav = $derived(activeKey(router.path, drawn))
  /** The phone's mark: the first six entries as petals, then More. */
  const marked = $derived(petals(drawn, nav, waiting))
  function openPetal(p: Petal) {
    if (p.entry?.external) window.open(p.href, '_blank', 'noopener,noreferrer')
    else router.go(p.href)
  }
  /** A plugin's page has the whole of main: no padding, no gap. */
  const fullPage = $derived(screen.name === 'plugin')
  const cannotRun = $derived(servingBanner(store.nodes))
  const hubDown = $derived(store.mesh?.hub.state === 'unreachable')
  const staleVersion = $derived(
    staleInterface(
      { version: __TRACON_VERSION__, build: __TRACON_BUILD__ },
      { version: store.node?.application_version, build: store.node?.interface_build },
    )
      ? versionLabel(store.node?.application_version, store.node?.application_build)
      : null,
  )
  const nodeStatus = $derived(
    nodeLight({
      connected: !store.connectionLost,
      node: store.node,
      cannotRun: cannotRun !== null,
      waiting,
      running: runningHere(store.sessions.values(), store.node?.id),
      awake: store.awake,
      now: clock.now,
    }),
  )
  const hubStatus = $derived(hubLight(store.mesh, clock.now))
  // Home also carries the sign-ins that need renewing and a newer bundle of
  // working agreements than the one installed, as lines of the same strip.
  const home = $derived(screen.name === 'home' && !lookup)
  const policyBehind = $derived.by(() => {
    const policy = store.node?.policy
    return home && policy?.trusted && policy.shipped > policy.running ? policy : null
  })
  const statusLines = $derived(
    linesFor({
      connectionLost: store.connectionLost,
      node: store.node,
      cannotRun,
      stale: staleVersion
        ? { running: staleVersion, page: versionLabel(__TRACON_VERSION__, __TRACON_BUILD__) }
        : null,
      restart: restartBanner(store.restart),
      hubDown,
      reconnected: store.reconnected,
      signIns: home
        ? signInsNeeded(store.nodes, store.providers).map((entry) => ({
            provider: providerLabel(entry.provider),
            nodes: entry.nodes.map((node) => node.name),
            href: providerCardHref(entry.nodes[0].id),
          }))
        : [],
      policy: policyBehind,
    }),
  )
</script>

{#if store.authRequired}
  <Login />
{:else if approving.id}
  <DeviceApproval id={approving.id} ondone={closeApproval} />
{:else if homeConfirming.ask}
  <HomeConfirm ask={homeConfirming.ask} ondone={closeHomeConfirm} />
{:else if screen.name === 'doc-preview'}
  <DocPreview channel={screen.channel} slug={screen.slug} />
{:else}
<div class="shell" class:narrow={collapsed}>
  <nav class="rail">
    {#if collapsed}
      <!-- Collapsed, the mark is the only thing at the top of the rail and it
           reads as a button. Make it one: the way back out. -->
      <button class="brand" type="button" onclick={toggleRail} aria-label="Expand navigation" title="Expand">
        <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /><path d="M12 12l6-6" /><circle cx="12" cy="12" r="1.4" fill="currentColor" /></svg>
      </button>
    {:else}
      <div class="brand">
        <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /><path d="M12 12l6-6" /><circle cx="12" cy="12" r="1.4" fill="currentColor" /></svg>
        <span class="lbl">tracon</span>
      </div>
    {/if}
    {#each drawn as e (e.key)}
      <a href={e.href} {...linkAttrs(e)} class:on={nav === e.key} title={collapsed ? e.label : undefined} aria-label={collapsed ? e.label : undefined}>
        <NavIcon entry={e} />
        <span class="lbl">{e.label}</span>
        {#if e.key === 'home' && waiting > 0}<span class="n">{waiting}</span>{/if}
      </a>
    {/each}
    <span class="sp"></span>
    <a href="/settings" class:on={nav === 'settings'}>
      <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="3" /><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1" /></svg>
      <span class="lbl">Settings</span>
    </a>
    <!-- A long name is cut rather than wrapped. What is wrong is in the
         strip; the light and its word only say that something is. -->
    <div class="foot">
      <span class="light" title={[`node: ${nodeStatus.state}`, ...nodeStatus.detail].join('\n')} aria-label="node: {nodeStatus.state}"
        ><i class="dot {nodeStatus.tone}"></i><span class="lbl">{store.node?.name ? `${store.node.name} · ` : ''}{nodeStatus.word}</span></span
      >
      {#if hubStatus}
        <span class="light" title="hub: {hubStatus.state}" aria-label="hub: {hubStatus.state}"
          ><i class="dot {hubStatus.tone}"></i><span class="lbl">{hubStatus.word}</span></span
        >
      {/if}
    </div>
    <button class="collapse" type="button" onclick={toggleRail} title="Collapse">
      <svg viewBox="0 0 24 24"><path d="M15 6l-6 6 6 6" /></svg>
      <span class="lbl">Collapse</span>
    </button>
  </nav>

  <main class:full={fullPage}>
    <StatusStrip lines={statusLines} onretry={() => store.retry()} />
    {#if lookup}
      <NameLookup {lookup} />
    {:else if screen.name === 'review'}
      <Review id={screen.id} />
    {:else if screen.name === 'approval'}
      <Approval id={screen.id} />
    {:else if screen.name === 'issue-draft'}
      <IssueDraft id={screen.id} />
    {:else if screen.name === 'promotion'}
      <Promotion id={screen.id} />
    {:else if screen.name === 'session'}
      <Session id={screen.id} />
    {:else if screen.name === 'sessions'}
      <Sessions />
    {:else if screen.name === 'reviews'}
      <Reviews />
    {:else if screen.name === 'enroll'}
      <Enroll />
    {:else if screen.name === 'usage'}
      <Metrics />
    {:else if screen.name === 'task'}
      <WorkItem id={screen.id} />
    {:else if screen.name === 'tasks'}
      <Work />
    {:else if screen.name === 'more'}
      <More />
    {:else if screen.name === 'doc'}
      <Doc channel={screen.channel} slug={screen.slug} edit={screen.edit} />
    {:else if screen.name === 'docs'}
      <Docs />
    {:else if screen.name === 'memories'}
      <Memories />
    {:else if screen.name === 'schedules'}
      <Schedules />
    {:else if screen.name === 'plugins'}
      <Plugins />
    {:else if screen.name === 'plugin'}
      <Plugin name={screen.id} />
    {:else if screen.name === 'settings'}
      <Settings />
    {:else}
      <Home />
    {/if}
  </main>

  <!-- On a phone the mark in the thumb corner is the navigation: hold, slide
       to a destination, release. Its scrim covers plugin frames too, so it
       belongs to the shell. The rail stays the desktop's. -->
  {#if surface.phone}
    <Bloom items={marked} side={markSide.side} dot={waiting > 0} onselect={openPetal}>
      {#snippet icon(p)}
        {#if p.entry}<NavIcon entry={p.entry} size={19} />{:else}<svg viewBox="0 0 24 24"><circle cx="6" cy="12" r="1.3" /><circle cx="12" cy="12" r="1.3" /><circle cx="18" cy="12" r="1.3" /></svg>{/if}
      {/snippet}
    </Bloom>
  {/if}
</div>
{/if}
<!-- Above every screen: the passkey a remote admin action waits on, and the
     offer to add one right after pairing. -->
<StepUpPrompt />
<PasskeyOffer />
<!-- An allowed call that did not run, said wherever the operator is now. -->
{#if !store.authRequired}<OutcomeToasts />{/if}

<style>
  .shell { display: grid; grid-template-columns: 172px minmax(0, 1fr); min-height: 100vh; }
  .shell.narrow { grid-template-columns: 52px minmax(0, 1fr); }
  .rail { background: var(--s1); display: flex; flex-direction: column; padding: 12px 0; gap: 2px; overflow: hidden; position: sticky; top: 0; height: 100vh; }
  button.brand { background: none; border: 0; cursor: pointer; color: inherit; width: 100%; }
  .brand { display: flex; align-items: center; gap: 10px; padding: 4px 16px 14px; font: 600 15px var(--sans); letter-spacing: 0.06em; text-transform: uppercase; white-space: nowrap; }
  .rail :global(svg), .rail :global(img) { width: 17px; height: 17px; flex-shrink: 0; stroke: currentColor; fill: none; stroke-width: 1.7; stroke-linecap: round; stroke-linejoin: round; }
  .rail a, .rail button { display: flex; align-items: center; gap: 10px; padding: 8px 16px; color: var(--ink2); text-decoration: none; font: 500 14px var(--sans); white-space: nowrap; position: relative; background: none; border: 0; cursor: pointer; text-align: left; }
  .rail a.on { color: var(--ink); box-shadow: inset 2px 0 0 var(--acc); background: var(--s2); }
  .lbl { flex: 1; }
  .n { font: 12px var(--mono); color: var(--wait); }
  .sp { flex: 1; }
  /* Sits at the bottom because `sp` above it grows; this must not. */
  .foot { padding: 8px 16px; font: 11.5px var(--mono); color: var(--dim); display: flex; flex-direction: column; gap: 3px; min-width: 0; flex: none; }
  /* The dot centred under the nav icons, the word under their labels. */
  .light { display: flex; align-items: center; gap: 15px; padding-left: 5px; cursor: default; min-width: 0; }
  .light .lbl { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--ink2); }
  .light .dot { width: 7px; height: 7px; border-radius: 50%; flex: none; background: var(--dim); opacity: 0.6; }
  .light .dot.ok { background: var(--ok); opacity: 1; }
  .light .dot.wait { background: var(--wait); opacity: 1; }
  .light .dot.crit { background: var(--crit); opacity: 1; }
  .rail button { color: var(--dim); }
  .rail button:hover { color: var(--ink); }
  .narrow .lbl { display: none; }
  .narrow .light { justify-content: center; padding-left: 0; }
  .narrow .foot { padding-left: 0; padding-right: 0; }
  .narrow .rail a, .narrow .rail button, .narrow .brand { padding-left: 0; padding-right: 0; justify-content: center; }
  .narrow .n { position: absolute; top: 2px; right: 8px; font-size: 10px; }
  .narrow .collapse svg { transform: rotate(180deg); }
  main { padding: 18px 22px 22px; display: flex; flex-direction: column; gap: 16px; min-width: 0; }
  main.full { padding: 0; gap: 0; }
  @media (max-width: 700px) {
    .shell, .shell.narrow { grid-template-columns: minmax(0, 1fr); }
    .rail { display: none; }
    /* The last control of any page scrolls clear of the mark. */
    main { padding: 14px 12px calc(96px + env(safe-area-inset-bottom) + var(--dock)); }
    /* A plugin's frame ends above the strip that holds the mark (Plugin.svelte). */
    main.full { padding: 0; }
  }
</style>
