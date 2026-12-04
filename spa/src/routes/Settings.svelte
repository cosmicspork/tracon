<script lang="ts">
  // Canonical configuration home, in four tabs by where a setting applies
  // (#1300): Everywhere (the whole mesh), Channels (every node that holds
  // a channel), Nodes (one machine, picked with the one switcher) and This
  // device (this browser). Each card says what it applies to (`Scope`).
  import { onMount, tick, untrack } from 'svelte'
  import Name from '../components/Name.svelte'
  import { nodeDisplayName } from '../lib/names'
  import { isTauri } from '@tauri-apps/api/core'
  import LaunchManifest from '../components/LaunchManifest.svelte'
  import ChannelSettingsWaiting from '../components/settings/ChannelSettingsWaiting.svelte'
  import ChannelPlugins from '../components/settings/ChannelPlugins.svelte'
  import Navigation from '../components/settings/Navigation.svelte'
  import QrScanner from '../components/QrScanner.svelte'
  import { api } from '../lib/api'
  import { admin } from '../lib/admin'
  import ChannelMeters from '../components/ChannelMeters.svelte'
  import ChannelNotifications from '../components/ChannelNotifications.svelte'
  import CredentialSettings from '../components/CredentialSettings.svelte'
  import Credentials from '../components/Credentials.svelte'
  import Help from '../components/Help.svelte'
  import Notifications from '../components/Notifications.svelte'
  import ProviderCard from '../components/ProviderCard.svelte'
  import AddProviderChooser from '../components/settings/AddProviderChooser.svelte'
  import AddCustomProvider from '../components/settings/AddCustomProvider.svelte'
  import { providerChannelSeed } from '../lib/channel'
  import { connectableProviders } from '../lib/providers'
  import HubRollups from '../components/HubRollups.svelte'
  import AdminAccess from '../components/settings/AdminAccess.svelte'
  import Passkeys from '../components/settings/Passkeys.svelte'
  import Maintenance from '../components/settings/Maintenance.svelte'
  import DataHeld from '../components/settings/DataHeld.svelte'
  import ServiceVolumes from '../components/settings/ServiceVolumes.svelte'
  import McpServers from '../components/settings/McpServers.svelte'
  import Plugins from '../components/settings/Plugins.svelte'
  import Repositories from '../components/settings/Repositories.svelte'
  import MeshAdministration from '../components/settings/MeshAdministration.svelte'
  import NodeList from '../components/settings/NodeList.svelte'
  import PeerConfig from '../components/settings/PeerConfig.svelte'
  import NodePicker from '../components/settings/NodePicker.svelte'
  import NodeRestart from '../components/settings/NodeRestart.svelte'
  import Scope from '../components/settings/Scope.svelte'
  import ChannelPicker from '../components/settings/ChannelPicker.svelte'
  import { settingsChannel, shownChannel } from '../lib/settingsChannel.svelte'
  import { settingsNode } from '../lib/settingsNode.svelte'
  import PeerChannels from '../components/settings/PeerChannels.svelte'
  import { peerFailure } from '../lib/peer-admin'
  import SharedSignIns from '../components/settings/SharedSignIns.svelte'
  import PolicyManagement from '../components/settings/PolicyManagement.svelte'
  import ModelPicker from '../components/ModelPicker.svelte'
  import Card from '../components/settings/Card.svelte'
  import { Segmented, Toggle } from '@tracon/ui/svelte'
  import ConfigForm from '../components/settings/ConfigForm.svelte'
  import { preferences as desktopPreferences, setPreferences as setDesktopPreferences, type DesktopPrefs } from '../lib/desktop-prefs'
  import { setTheme, storedTheme, themes, type Theme } from '../lib/theme'
  import {
    check as checkDesktopUpdate,
    desktopUpdateAction,
    desktopUpdatesAvailable,
    install as installDesktopUpdate,
    status as desktopUpdateStatus,
  } from '../lib/desktop-update'
  import {
    offersRecoveryRestart,
    installCli as installDesktopCli,
    nodeOwnerSummary,
    restartNode as restartDesktopNode,
    setupStatus as desktopSetupStatus,
    type SetupStatus,
  } from '../lib/desktop-setup'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { remedy } from '../lib/refusal'
  import { capabilityName, capabilityTone, elsewhereLines, roomLine } from '../lib/capabilities'
  import { nodeHarnesses } from '../lib/nodes'
  import { versionLabel } from '../lib/version'
  import type { HarnessState } from '../lib/types'
  import {
    exhaustionDefaults,
    exhaustionPatch,
    modelPatch,
    phaseDefaults,
    reviewTriggers,
    triggerPatch,
    type ReviewSource,
  } from '../lib/bindings'
  import { modelSummary, probeFailureLine, recentModelValues } from '../lib/models'
  import { hashToken, loginUrl, mintToken } from '../lib/settings'
  import { contextOf, saveOps, type SaveOutcome } from '../lib/config-form'
  import { router } from '../lib/router.svelte'
  import { openApproval } from '../lib/approving.svelte'
  import { canScan, scanEnvironment } from '../lib/scan'
  import { SETTINGS_SECTIONS, settingsSection } from '../lib/routes'
  import { store } from '../lib/store.svelte'
  import type { UpdateStatus } from '../lib/desktop-update'
  import type { AuthorityGrant, BoundaryCheck, BoundaryResult, ChannelInfo, ProviderCapabilities, ConfigOp, EnrollStatus, ExhaustionChoice, ExhaustionPolicy, NodeConfig, PolicyRule, ReviewTrigger } from '../lib/types'

  const local = $derived(store.node?.loopback ?? false)
  // A phone reads a device approval's QR here, in the app that holds the
  // session and the passkey. Not in the desktop app: it is the window that
  // asks, not the one that approves.
  const scannable = canScan(scanEnvironment(typeof window !== 'undefined' && isTauri()))
  const origin = typeof location === 'undefined' ? '' : location.origin
  const params = $derived(new URLSearchParams(router.search))
  // Old anchors (#maintenance, #devices, #data, #repositories) are moved to
  // the section that holds them now by the router; see lib/routes.ts.
  const sections = SETTINGS_SECTIONS
  /** What each tab's settings apply to, said under the tabs. */
  const SCOPE_LINE: Record<string, string> = {
    everywhere: 'Set once for every node of the mesh: policy, who holds the operator key, passkeys, the node list.',
    channels: 'What a channel carries, on every node that holds it: its repositories, credentials, models and budget.',
    nodes: 'What stays on one machine: its sign-ins, plugins, grants, node.toml and maintenance. Pick the node above them.',
    device: 'This browser and the app it runs in, on no other device.',
  }
  const activeSection = $derived(settingsSection(router.hash))
  // A phone scrolls the tabs sideways; the open one must not be off-screen.
  let sectionNav = $state<HTMLElement>()
  $effect(() => {
    void activeSection
    tick().then(() => sectionNav?.querySelector('a.on')?.scrollIntoView({ inline: 'nearest', block: 'nearest' }))
  })
  let adminRevision = $state(0)
  // Bumped when either credential card changes what the node holds, so the
  // other re-reads it.
  let credentialsVersion = $state(0)
  // A link that names a node (`?node=`, a provider card's) opens the
  // switcher on it.
  $effect(() => {
    const requested = params.get('node')
    if (requested === null) return
    untrack(() => settingsNode.pick(requested === store.node?.id ? '' : requested))
  })
  const selectedNode = $derived(
    (settingsNode.node ? store.nodes.find((node) => node.id === settingsNode.node) : null) ??
      store.node ??
      null,
  )
  const selfName = $derived(store.node?.name ?? 'the serving node')
  /** Who a Nodes card applies to: the node the switcher picked. */
  const nodeScope = $derived(selectedNode?.name ? selectedNode.name : 'this node')
  const selectedProviders = $derived(
    connectableProviders(selectedNode?.is_self ? store.providers : (selectedNode?.providers ?? [])),
  )
  const selectedNodeName = $derived(selectedNode?.name ?? 'the serving node')
  const selectedNodeIsServing = $derived(selectedNode?.id === store.node?.id)
  const externalChannels = $derived(
    store.channels.filter((c) => !c.archived).map((c) => c.name),
  )
  const externalStopped = $derived(
    new Set(
      store.channels
        .filter((c) => c.bindings?.external_stopped === true || c.bindings?.external_paused === true)
        .map((c) => c.name),
    ),
  )
  let stoppingExternal = $state('')
  function setExternalStopped(channel: string, stopped: boolean) {
    return act('external-stop', async () => {
      await (stopped ? api.externalStop(channel) : api.externalStart(channel))
      stoppingExternal = ''
      await store.refetch()
    })
  }
  const refused = $derived(store.node?.state === 'refused')

  let busy = $state('')
  let error = $state('')
  let checks = $state<BoundaryCheck[] | null>(null)
  let sandboxes = $state<ProviderCapabilities[]>([])

  async function act(what: string, f: () => Promise<unknown>) {
    busy = what
    error = ''
    try {
      await f()
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = ''
    }
  }

  // --- boundary ---------------------------------------------------------
  function checked(result: BoundaryResult) {
    checks = result.checks.checks
    sandboxes = result.providers ?? []
  }

  // A session runs whichever harness its model's credential allows, so each
  // image has to be there and current, not only the configured one's. The
  // node builds them itself as it starts; `tracon setup` is the manual way.
  function imageNote(h: HarnessState): string {
    const building = store.node?.reconciling === true
    switch (h.image_state) {
      case 'current':
        return 'image current'
      case 'stale':
        return building ? 'image stale · the node is rebuilding it' : 'image stale · run `tracon setup` at the node'
      case 'missing':
        return building ? 'image missing · the node is building it' : 'image missing · run `tracon setup` at the node'
      default:
        return 'image not judged here'
    }
  }

  // --- the model catalogue ----------------------------------------------
  // The node probes its catalogue again whenever what it would find changes:
  // a provider connected, its declared models saved, a provider removed, a
  // boundary that passes. Only a probe that failed needs the operator, so
  // that is all this says, with a retry; the count per provider afterwards
  // shows a connected provider that still offers nothing.
  let modelNote = $state('')
  const probeFailure = $derived(selectedNodeIsServing ? probeFailureLine(store.node?.models_probe_failure, clock.now) : null)

  function retryProbe() {
    modelNote = ''
    return act('models', async () => {
      modelNote = modelSummary(await api.refreshModels(), selectedProviders)
    })
  }

  // --- configuration ----------------------------------------------------
  // What the cards outside the configuration form read from node.toml (a
  // provider's endpoint and models, whether external harnesses are on).
  // The form under Configuration reads and saves its own copy.
  let cfg = $state<NodeConfig | null>(null)
  let configError = $state('')
  // A one-shot read at mount, not an effect: nothing reactive decides when
  // node.toml should be re-read, and saving reloads it explicitly.
  async function loadConfig() {
    try {
      cfg = await api.config()
      configError = ''
    } catch (e) {
      configError = e instanceof Error ? e.message : String(e)
    }
  }
  void loadConfig()
  const configContext = $derived(cfg ? contextOf(cfg, local) : null)

  // --- a provider's keys ------------------------------------------------
  // Each provider's card in Connections edits its own endpoint and declared
  // models and saves them here: per-key operations decided against the
  // version this page read, confirmed with a passkey off the node.
  async function saveProvider(ops: ConfigOp[], keys: string[]): Promise<SaveOutcome> {
    if (!cfg) return { kind: 'failed', message: 'node.toml has not been read yet.' }
    const outcome = await saveOps((hash, o) => api.patchConfig(hash, o), cfg.hash, ops, keys)
    if (outcome.kind === 'saved') void store.refreshRestart()
    if (outcome.kind === 'saved' || outcome.kind === 'conflict') await loadConfig()
    return outcome
  }

  // --- adding a provider --------------------------------------------------
  // The chooser is the only way a provider is added: the two subscriptions
  // trigger the harness's own sign-in immediately (no new endpoint needed —
  // `anthropic`/`openai-codex` are always in `cfg.providers`); the API-key/
  // custom path seals a credential, then registers a provider naming it.
  let addProvider = $state<'closed' | 'chooser' | 'custom'>('closed')
  let addProviderNote = $state('')

  function openAddProvider() {
    addProvider = 'chooser'
    addProviderNote = ''
  }
  function closeAddProvider() {
    addProvider = 'closed'
  }
  function connectBuiltin(name: 'anthropic' | 'openai-codex') {
    if (!selectedNode) return
    return act(`connect-${name}`, async () => {
      await api.nodeConnectProvider(
        selectedNode.id,
        name,
        providerChannelSeed({
          nodeDefault: selectedNode.default_channel,
          channels: store.channels,
          nodeId: selectedNode.id,
        }),
        false,
        true,
      )
      await store.refetch()
      addProvider = 'closed'
    })
  }
  function onCustomProviderCreated(name: string) {
    addProvider = 'closed'
    void store.refreshRestart()
    addProviderNote = `${name} saved to node.toml. Restart the node for it to be available.`
    void loadConfig()
  }

  // --- channels ---------------------------------------------------------
  let channelName = $state('')
  let channelNote = $state('')
  function addChannel() {
    return act('channel', async () => {
      const res = await api.createChannel(channelName.trim())
      channelNote = res.created ? `created ${res.name}` : `${res.name} was already here`
      if (res.note) channelNote += ` · ${res.note}`
      await store.refetch()
      settingsChannel.pick(res.name)
      channelName = ''
    })
  }


  let authority = $state<{ policy: { version: number; rules: PolicyRule[]; trusted: boolean }; grants: AuthorityGrant[] } | null>(null)
  let grant = $state({
    action: 'merge' as AuthorityGrant['action'],
    verdict: 'ask' as AuthorityGrant['verdict'],
    target: '',
    channel: '',
    session_id: null as string | null,
    revision: null as string | null,
    expires_ms: null as number | null,
    reason: '',
  })
  let grantResource = $state<'repository' | 'deployment' | 'plugin' | 'advanced'>('repository')
  let grantConfirmation = $state<Omit<AuthorityGrant, 'id' | 'revoked_ms' | 'created_ms'> | null>(null)
  let revoking = $state('')
  const grantTargetHint = $derived(
    grantResource === 'repository'
      ? 'github:owner/repo:pr:42'
      : grantResource === 'deployment'
        ? 'gitlab:group/project:environment:staging'
        : grantResource === 'plugin'
          ? 'plugin:jira-review__transition:<sha256, from the card>'
          : 'canonical, no-space identifier',
  )
  /** The node whose local grants are shown and changed, as the switcher
      picks it: empty for this one, or a peer, changed with the operator's
      word for it. */
  const grantsNode = $derived(settingsNode.node)
  let authorityError = $state('')
  const grantsNodeName = $derived(grantsNode ? nodeDisplayName(store.nodes, grantsNode) : (store.node?.name ?? 'the serving node'))
  async function loadAuthority() {
    const reading = grantsNode
    try {
      const read = await api.authorityGrants(reading)
      if (reading !== grantsNode) return
      authority = read
      authorityError = ''
    } catch (cause) {
      if (reading !== grantsNode) return
      authority = null
      authorityError = peerFailure(store.nodes, reading, cause)
    }
  }
  // Read again whenever the switcher picks another node.
  $effect(() => {
    void grantsNode
    untrack(() => {
      authority = null
      authorityError = ''
      grantConfirmation = null
      revoking = ''
      void loadAuthority()
    })
  })
  function preparedGrant(): Omit<AuthorityGrant, 'id' | 'revoked_ms' | 'created_ms'> {
    return {
      ...grant,
      channel: grant.channel.trim() || (store.node?.default_channel ?? 'personal'),
      target: grant.target.trim(),
      revision: grant.revision?.trim() || null,
      session_id: grant.session_id?.trim() || null,
      reason: grant.reason.trim(),
    }
  }
  function reviewGrant() {
    const next = preparedGrant()
    if (!next.target || /\s/.test(next.target) || !next.reason) {
      error = 'Choose one canonical target and explain why this narrow local grant is needed.'
      return
    }
    grantConfirmation = next
  }
  function saveGrant() {
    const confirmedGrant = grantConfirmation
    if (!confirmedGrant) return
    return act('authority', async () => {
      await api.createAuthorityGrant(confirmedGrant, grantsNode)
      grant = { action: 'merge', verdict: 'ask', target: '', channel: '', session_id: null, revision: null, expires_ms: null, reason: '' }
      grantConfirmation = null
      await loadAuthority()
    })
  }
  function revokeGrant(id: string) {
    return act('authority', async () => {
      await api.revokeAuthorityGrant(id, grantsNode)
      await loadAuthority()
    })
  }
  // --- phase models -----------------------------------------------------
  // A channel decides which model plans and which one builds, so the operator
  // names them once instead of at every start. The node reads the same keys.
  const models = $derived.by(() => {
    const seen = new Map<string, string>()
    for (const n of store.nodes) for (const m of n.models) seen.set(m.value, m.name)
    return [...seen].map(([value, name]) => ({ value, name }))
  })
  const recentModels = $derived(recentModelValues(store.sessions.values()))
  let savedChannel = $state('')
  const open_channels = $derived(store.channels.filter((c) => !c.archived))
  const archived_channels = $derived(store.channels.filter((c) => c.archived))
  /** The channel the Channels tab shows, picked with its one switcher. */
  const shownCh = $derived(shownChannel(store.channels, settingsChannel.channel))
  function archiveChannel(name: string, away: boolean) {
    return act('channel-archive', async () => {
      await (away ? api.archiveChannel(name) : api.unarchiveChannel(name))
      await store.refetch()
    })
  }
  let deleting = $state('')
  function deleteChannel(name: string) {
    return act('channel-delete', async () => {
      await api.deleteChannel(name)
      deleting = ''
      await store.refetch()
    })
  }
  // A fallback policy picked before its model: held here until the model is
  // chosen, because the node refuses sessions on a fallback with no model.
  let exhaustionDraft = $state<Record<string, ExhaustionChoice>>({})
  function bindExhaustion(channel: string, choice: ExhaustionChoice) {
    const patch = exhaustionPatch(choice.policy, choice.fallback)
    if (patch === null) {
      exhaustionDraft[channel] = choice
      return
    }
    return act('binding', async () => {
      await api.createChannel(channel)
      await api.putChannelBindings(channel, patch)
      await store.refetch()
      delete exhaustionDraft[channel]
      savedChannel = channel
    })
  }
  function bindTrigger(channel: ChannelInfo, source: ReviewSource, trigger: ReviewTrigger) {
    return act('binding', async () => {
      await api.createChannel(channel.name)
      await api.putChannelBindings(channel.name, triggerPatch(channel.bindings, source, trigger))
      await store.refetch()
      savedChannel = channel.name
    })
  }
  // How many times the node hands a failed check on a published change back
  // to its session; 0 is off (`follow_up` on the channel).
  function followUpsOf(bindings: Record<string, unknown> | null | undefined): number {
    const f = (bindings?.follow_up ?? null) as { ci?: boolean; max?: number } | null
    return f?.ci === true ? (typeof f.max === 'number' ? f.max : 2) : 0
  }
  function bindFollowUp(channel: string, max: number) {
    return act('binding', async () => {
      await api.createChannel(channel)
      await api.putChannelBindings(channel, { follow_up: max > 0 ? { ci: true, max } : null })
      await store.refetch()
      savedChannel = channel
    })
  }
  function bindModel(channel: string, phase: 'plan' | 'execute' | 'review', model: string) {
    return act('binding', async () => {
      // A standalone node lists channels it has no row for; the create is
      // idempotent and gives the bindings somewhere to live.
      await api.createChannel(channel)
      await api.putChannelBindings(channel, modelPatch(phase, model))
      await store.refetch()
      savedChannel = channel
    })
  }

  // --- access -----------------------------------------------------------
  let rotatingToken = $state(false)
  function confirmIssueToken() {
    rotatingToken = false
    return issueToken()
  }

  let issued = $state<{ token: string; svg: string; applied: boolean } | null>(null)
  let publicUrl = $state('')
  function issueToken() {
    return act('token', async () => {
      // Minted here: the node is told the hash and never the token itself.
      const token = mintToken()
      const base = publicUrl.trim() || location.origin
      const { svg } = await api.qr(loginUrl(base, token))
      // Retain the replacement before revoking any session. QR generation or
      // a lost response must not discard the only copy of a newly active token.
      issued = { token, svg, applied: false }
      await api.setToken(await hashToken(token))
      issued.applied = true
      try {
        await admin.login(token)
      } finally {
        adminRevision += 1
      }
    })
  }

  // --- mesh -------------------------------------------------------------
  const paired = $derived(store.mesh !== null && store.mesh.hub.state !== 'disabled')
  let unpairing = $state(false)
  let unpaired = $state(false)
  const hubState = $derived(
    unpaired
      ? 'unpaired · restart to disconnect'
      : store.mesh?.hub.state === 'connected'
        ? 'connected'
        : store.mesh?.hub.state === 'unreachable'
          ? 'unreachable'
          : 'not paired',
  )
  const hubHost = $derived.by(() => {
    const url = store.mesh?.hub_url
    if (!url) return ''
    try {
      return new URL(url).host
    } catch {
      return url
    }
  })
  function unpair() {
    return act('unpair', async () => {
      const res = await api.meshUnpair()
      unpairing = false
      unpaired = true
      if (res.restart_required) void store.refreshRestart()
    })
  }
  let hubUrl = $state('')
  let meshInit = $state<Awaited<ReturnType<typeof api.meshInit>> | null>(null)
  let admitCopied = $state(false)
  let admitCopyError = $state('')
  function initMesh() {
    return act('mesh', async () => {
      meshInit = await api.meshInit(hubUrl.trim())
      admitCopied = false
      admitCopyError = ''
      void store.refreshRestart()
    })
  }
  async function copyAdmit() {
    if (!meshInit) return
    admitCopyError = ''
    try {
      await navigator.clipboard.writeText(meshInit.admit_with)
      admitCopied = true
    } catch (e) {
      admitCopyError = e instanceof Error ? e.message : String(e)
    }
  }

  let invitation = $state('')
  let enroll = $state<EnrollStatus | null>(null)
  let enrollPollError = $state('')
  let poll: ReturnType<typeof setInterval> | undefined
  function stopEnrollPoll() {
    if (poll) clearInterval(poll)
    poll = undefined
  }
  async function readEnroll(): Promise<boolean> {
    try {
      const next = await api.enrollStatus()
      enroll = next
      enrollPollError = ''
      if (next.done) {
        stopEnrollPoll()
        if (next.restart_required) void store.refreshRestart()
        await store.refetch()
      }
      return next.done
    } catch (e) {
      stopEnrollPoll()
      enrollPollError = e instanceof Error ? e.message : String(e)
      return true
    }
  }
  function startEnroll() {
    return act('enroll', async () => {
      stopEnrollPoll()
      enroll = null
      enrollPollError = ''
      await api.startEnroll(invitation.trim())
      invitation = ''
      const done = await readEnroll()
      if (!done) poll = setInterval(() => void readEnroll(), 2000)
    })
  }

  // The node interface normally lives at a loopback origin. Its remote Tauri
  // capability is intentionally unavailable to an ordinary browser or a node
  // reached elsewhere, so a null result means there is no desktop UI to show.
  let desktopUpdate = $state<UpdateStatus | null>(null)
  let desktopUpdateError = $state('')
  const desktopAction = $derived(
    desktopUpdate ? desktopUpdateAction(desktopUpdate) : null,
  )
  let desktopSetup = $state<SetupStatus | null>(null)
  let desktopSetupError = $state('')
  let desktopBusy = $state(false)
  let desktopPrefs = $state<DesktopPrefs | null>(null)
  let desktopPrefsError = $state('')
  let theme = $state<Theme>(storedTheme())

  // Whether the app offers its recovery restart follows whether the node
  // answers: read again whenever the connection to it comes or goes.
  $effect(() => {
    void store.connected
    if (!desktopUpdatesAvailable()) return
    desktopSetupStatus()
      .then((s) => (desktopSetup = s))
      .catch(() => {})
  })

  onMount(() => {
    if (desktopUpdatesAvailable()) {
      desktopPreferences()
        .then((p) => (desktopPrefs = p))
        .catch((e) => (desktopPrefsError = e instanceof Error ? e.message : String(e)))
    }
  })

  function chooseTheme(next: Theme) {
    theme = next
    setTheme(next)
  }

  async function setDesktopPref(update: Partial<DesktopPrefs>) {
    desktopPrefsError = ''
    try {
      desktopPrefs = await setDesktopPreferences(update)
    } catch (e) {
      desktopPrefsError = e instanceof Error ? e.message : String(e)
    }
  }

  async function runDesktop(f: () => Promise<SetupStatus>) {
    desktopBusy = true
    desktopSetupError = ''
    try {
      desktopSetup = await f()
    } catch (e) {
      desktopSetupError = e instanceof Error ? e.message : String(e)
    } finally {
      desktopBusy = false
    }
  }

  // Keep section navigation visible and focus the selected panel after it mounts.
  $effect(() => {
    void router.revision
    const section = activeSection
    void tick().then(() => {
      const panel = document.getElementById(`settings-${section}`)
      if (panel) {
        panel.focus({ preventScroll: true })
        // A link naming a block inside the section scrolls there itself once
        // that block has loaded.
        if (!params.get('focus')) window.scrollTo({ top: 0 })
      }
    })
  })
  onMount(() => stopEnrollPoll)

  onMount(() => {
    let disposed = false
    let timer: ReturnType<typeof setInterval> | undefined
    const readUpdate = async () => {
      try {
        const next = await desktopUpdateStatus()
        if (disposed || !next) return
        desktopUpdate = next
        desktopUpdateError = ''
        if (!['checking', 'downloading'].includes(next.state) && timer) {
          clearInterval(timer)
          timer = undefined
        } else if (['checking', 'downloading'].includes(next.state) && !timer) {
          timer = setInterval(() => void readUpdate(), 500)
        }
      } catch (e) {
        if (!disposed) desktopUpdateError = e instanceof Error ? e.message : String(e)
      }
    }
    void readUpdate()
    return () => {
      disposed = true
      if (timer) clearInterval(timer)
    }
  })

  async function runDesktopUpdate() {
    if (!desktopUpdate || !desktopAction?.command) return
    // Read before the optimistic status below re-derives the action to null.
    const command = desktopAction.command
    const prior = desktopUpdate
    desktopUpdate =
      command === 'check'
        ? { ...prior, state: 'checking', available_version: undefined, message: undefined }
        : { ...prior, state: 'downloading', message: undefined }
    try {
      desktopUpdate =
        command === 'check'
          ? await checkDesktopUpdate()
          : await installDesktopUpdate()
    } catch (e) {
      desktopUpdate = {
        ...prior,
        state: 'failed',
        available_version: undefined,
        message: e instanceof Error ? e.message : String(e),
      }
    }
  }
</script>

<div class="h4">
  Settings
  <b>{store.node?.name ?? 'this node'}</b>
  {#if scannable}
    <span class="scan">
      <QrScanner
        label="Scan a QR code"
        accept={['approve']}
        onresult={(r) => {
          if (r.kind === 'approve') openApproval(r.id)
        }}
      />
    </span>
  {/if}
</div>

<nav class="section-nav" aria-label="Settings sections" bind:this={sectionNav}>
  {#each sections as [id, label] (id)}
    <a href="#{id}" class:on={activeSection === id} aria-current={activeSection === id ? 'page' : undefined}>{label}</a>
  {/each}
</nav>
<p class="scope-line">{SCOPE_LINE[activeSection]}</p>
{#if activeSection === 'nodes'}<NodePicker />{/if}
{#if activeSection === 'channels'}<ChannelPicker />{/if}

{#if error}<div class="banner crit">{error}</div>{/if}
{#if !local && activeSection !== 'device'}
  <div class="banner dim">
    You reached the serving node remotely. Changes to it are confirmed with your passkey; the few that read or run files on its own machine stay at the node and say so.
  </div>
{/if}

{#key adminRevision}
<div class="panel" id="settings-{activeSection}" tabindex="-1">
{#if activeSection === 'everywhere' || activeSection === 'nodes'}
  <AdminAccess onunlock={() => adminRevision += 1} />
{/if}

<!-- Everywhere: what one operator sets once for the whole mesh. -->
{#if activeSection === 'everywhere'}
<Scope label="every node">
  <PolicyManagement onapplied={loadAuthority} />

  <Card title="Hub" note={`The relay ${store.node?.name ?? 'this node'} dials out to. Without one, it's reachable only locally.`}>
    {#snippet actions()}
      <span class="chip" class:off={hubState !== 'connected'} class:bad={hubState === 'unreachable'}>{hubState}</span>
    {/snippet}
    {#if paired && store.mesh}
      {@const m = store.mesh}
      {@const down = m.hub.state === 'unreachable'}
      <div class="hub" class:off={down || unpaired}>
        <span class="bar"></span>
        <span class="nm">{hubHost}<small>{m.hub_url}</small></span>
        <span class="st">
          <span class="l" class:off={down}>
            {#if down && m.hub.state === 'unreachable'}
              unreachable for {formatAge(m.hub.since_ms, clock.now)}
            {:else if m.last_ok_ms}
              heard {formatAge(m.last_ok_ms, clock.now)} ago
            {/if}
          </span>
          <span>{m.queued} queued · {m.delivered_since_reconnect} delivered since reconnect{m.undecryptable ? ` · ${m.undecryptable} unreadable` : ''}{m.held ? ` · ${m.held} held for a key` : ''}</span>
          {#if m.last_error}<span class="l bad">{m.last_error}</span>{/if}
          {#if m.last_refusal}<span class="l bad">refused: {m.last_refusal}</span>{/if}
        </span>
        <div class="end">
          {#if unpaired}
            <small>Restart the serving node to disconnect.</small>
          {:else if unpairing}
            <span class="note crit">Forget this hub on restart? Channels and keys stay; joining again requires a new invitation.</span>
            <button class="lnk d" disabled={busy !== ''} onclick={unpair}>{busy === 'unpair' ? 'Unpairing…' : 'Confirm unpair'}</button>
            <button class="lnk" disabled={busy !== ''} onclick={() => (unpairing = false)}>Keep mesh</button>
          {:else}
            <button class="lnk d" disabled={busy !== ''} onclick={() => (unpairing = true)}>Unpair</button>
          {/if}
        </div>
      </div>
    {/if}
    {#if !paired}
      <div class="pairing">
        <label class="field">
          <span>Join an existing hub</span>
          <input bind:value={invitation} placeholder="full invitation URL" spellcheck="false" />
          <small>From <code>tracon mesh invite</code>.</small>
        </label>
        <div class="acts">
          <button class="btn" onclick={startEnroll} disabled={!invitation.trim() || busy !== ''}>
            {busy === 'enroll' ? 'Joining…' : 'Join hub'}
          </button>
        </div>
        {#if enroll}
          <ul class="log">
            {#each enroll.lines as line, i (i)}<li>{line}</li>{/each}
            {#if enroll.error}<li class="bad">{enroll.error}</li>{/if}
          </ul>
          {#if enroll.done && enroll.channels.length}<small>Channels received: {enroll.channels.join(', ')}.</small>{/if}
          {#if enroll.done && enroll.restart_required}<small class="good">Joined. Restart the node to connect.</small>{/if}
        {/if}
        {#if enrollPollError}<small class="bad">{enrollPollError}</small>{/if}
        <details class="first-node">
          <summary>Set up the first node</summary>
          <div class="first-node-body">
            <label class="field">
              <span>Hub URL</span>
              <input bind:value={hubUrl} placeholder="https://hub.example.com" spellcheck="false" />
              <small>Creates the mesh channel and trusts this hub.</small>
            </label>
            <div class="acts">
              <button class="btn" onclick={initMesh} disabled={!hubUrl.trim() || busy !== ''}>{busy === 'mesh' ? 'Preparing…' : 'Prepare first node'}</button>
            </div>
            {#if meshInit}
              <div class="mesh-result">
                <b>Serving node prepared</b>
                <small>Hub URL: {meshInit.hub_url}</small>
                <label class="field"><span>Hub admission value</span><input value={meshInit.admit_with} readonly /></label>
                <div class="copy-value">
                  <button class="lnk" onclick={copyAdmit}>{admitCopied ? 'Copied' : 'Copy'}</button>
                  {#if admitCopyError}<small class="bad">{admitCopyError}</small>{/if}
                </div>
                <ol><li>Configure and start the hub with that exact value.</li><li>Restart tracon on this node so it dials the hub.</li></ol>
              </div>
            {/if}
          </div>
        </details>
      </div>
    {/if}
  </Card>
  <NodeList />
  <SharedSignIns />
  <MeshAdministration />
  <HubRollups />
  <Passkeys />
  {#if !desktopUpdate && !desktopSetup && !desktopUpdatesAvailable()}
    <Card title="Version" note="This page, and the release each node runs.">
      <dl class="facts">
        <div><dt>This page</dt><dd>{versionLabel(__TRACON_VERSION__, __TRACON_BUILD__) || 'unknown build'}</dd></div>
        {#each store.nodes as node (node.id)}
          <div>
            <dt>{node.name}{node.is_self ? ' · serving' : ''}</dt>
            <dd>{versionLabel(node.application_version, node.application_build) || 'not reported'}{node.is_self || node.reachable ? '' : ' · last reported'}</dd>
          </div>
        {/each}
      </dl>
    </Card>
  {/if}
</Scope>
{/if}

<!-- Channels: what a channel carries, on every node that holds it. -->
{#if activeSection === 'channels'}
<Scope label={shownCh ? `nodes holding ${shownCh}` : 'the nodes holding each channel'}>
  <Card title="Channels" note="A channel is a shared key; only nodes holding it read its work. Each sets default plan, execute and review models.">
    <form class="inline-form" onsubmit={(event) => { event.preventDefault(); void addChannel() }}>
      <input bind:value={channelName} placeholder="New channel name" aria-label="New channel name" spellcheck="false" />
      <button class="btn" type="submit" disabled={!channelName.trim() || busy !== ''}>Create channel</button>
      {#if channelNote}<small>{channelNote}</small>{/if}
    </form>
    {#if store.channels.length === 0}
      <div class="empty">No channels yet.</div>
    {:else}
      {#if models.length === 0}
        <div class="empty">No node offers a model yet. Channel lifecycle still works; <a href="#nodes">connect a provider</a> before choosing model defaults.</div>
      {/if}
      <div class="channel-table">
        <div class="ch head" aria-hidden="true"><span>Channel</span><span>Plan model</span><span>Execute model</span><span>Review model</span><span></span></div>
        {#each open_channels.filter((c) => c.name === shownCh) as c (c.name)}
          {@const plan = phaseDefaults(c.bindings, 'plan')}
          {@const execute = phaseDefaults(c.bindings, 'execute')}
          {@const review = phaseDefaults(c.bindings, 'review')}
          {@const exh = exhaustionDraft[c.name] ?? exhaustionDefaults(c.bindings)}
          {@const triggers = reviewTriggers(c)}
          <div class="ch">
            <span class="nm">{c.name}</span>
            {#each [['plan', plan], ['execute', execute], ['review', review]] as const as [ph, b] (ph)}
              <label>
                <span class="phase">{ph === 'plan' ? 'Plan' : ph === 'execute' ? 'Execute' : 'Review'}</span>
                <ModelPicker
                  value={b.model ?? ''}
                  {models}
                  recent={recentModels}
                  none={ph === 'review' ? 'none' : 'per session'}
                  disabled={busy !== ''}
                  onchange={(v) => bindModel(c.name, ph, v)}
                />
              </label>
            {/each}
            <div class="end">
              {#if savedChannel === c.name}<small>saved · handed to members</small>{/if}
              <button class="lnk" disabled={busy !== ''} onclick={() => archiveChannel(c.name, true)}>Archive</button>
            </div>
            <div class="exh">
              {#each [['session', 'Review submissions from sessions here'], ['external', 'Review submissions from external harnesses']] as const as [source, label] (source)}
                <label>
                  <span>{label}</span>
                  <select
                    value={triggers[source]}
                    disabled={busy !== ''}
                    onchange={(e) => bindTrigger(c, source, e.currentTarget.value as ReviewTrigger)}
                  >
                    <option value="auto">auto · on submission</option>
                    <option value="manual">manual · from the review</option>
                  </select>
                </label>
              {/each}
              {#if !review.model}<small class="note">no review model chosen</small>{/if}
            </div>
            <div class="exh">
              <label>
                <span>When CI fails on a published change</span>
                <select
                  value={String(followUpsOf(c.bindings))}
                  disabled={busy !== ''}
                  onchange={(e) => bindFollowUp(c.name, Number(e.currentTarget.value))}
                >
                  <option value="0">tell me · I continue it</option>
                  <option value="1">hand it back to its session · once</option>
                  <option value="2">hand it back to its session · up to 2 times</option>
                  <option value="3">hand it back to its session · up to 3 times</option>
                </select>
              </label>
            </div>
            <div class="exh">
              <label>
                <span>When a provider is exhausted</span>
                <select
                  value={exh.policy}
                  disabled={busy !== ''}
                  onchange={(e) =>
                    bindExhaustion(c.name, { policy: e.currentTarget.value as ExhaustionPolicy, fallback: exh.fallback })}
                >
                  <option value="pause">pause until reset</option>
                  <option value="fallback">fall back, else wait for you</option>
                  <option value="fallback_then_wait">fall back, else pause until reset</option>
                </select>
              </label>
              {#if exh.policy !== 'pause'}
                <label>
                  <span>Fallback model</span>
                  <ModelPicker
                    value={exh.fallback ?? ''}
                    {models}
                    recent={recentModels}
                    none="choose a model"
                    disabled={busy !== ''}
                    onchange={(v) => bindExhaustion(c.name, { policy: exh.policy, fallback: v })}
                  />
                </label>
                {#if !exh.fallback}<small class="note">needs a fallback model</small>{/if}
              {/if}
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </Card>

  {#if archived_channels.length}
    <Card title="Archived channels" scope="every node" note="Kept in history. No new sessions.">
      <div class="channel-table">
        {#each archived_channels as c (c.name)}
          <div class="ch off">
            <span class="nm">{c.name}</span>
            {#if deleting === c.name}
              <span class="note crit">Delete this channel and its key from the serving node? Sessions and work remain in history; member nodes may still hold their copies until propagation.</span>
              <div class="end">
                <button class="lnk d" disabled={busy !== ''} onclick={() => deleteChannel(c.name)}>
                  {busy === 'channel-delete' ? 'Deleting…' : 'Confirm delete'}
                </button>
                <button class="lnk" disabled={busy !== ''} onclick={() => (deleting = '')}>Keep channel</button>
              </div>
            {:else}
              <span class="note">{c.nodes.length} node{c.nodes.length === 1 ? ' still holds' : 's still hold'} its key</span>
              <div class="end">
                <button class="lnk" disabled={busy !== ''} onclick={() => archiveChannel(c.name, false)}>Restore</button>
                <button class="lnk d" disabled={busy !== ''} onclick={() => (deleting = c.name)}>Delete</button>
              </div>
            {/if}
          </div>
        {/each}
      </div>
    </Card>
  {/if}

  {#if shownCh}<ChannelNotifications channel={shownCh} />{/if}
  {#if shownCh}<ChannelMeters channel={shownCh} />{/if}
  <ChannelSettingsWaiting channel={shownCh} />
  {#if shownCh}<LaunchManifest channel={shownCh} />{/if}
  <Repositories channel={shownCh} />
  {#if shownCh}<ChannelPlugins channel={shownCh} />{/if}
  <Credentials scope={selfName} version={credentialsVersion} onchange={() => (credentialsVersion += 1)} />

  <Card title="Forge tokens" scope={selfName} note={`GitHub and GitLab tokens on ${store.node?.name ?? 'the serving node'} and the channels each serves.`}>
    <CredentialSettings version={credentialsVersion} onchange={() => (credentialsVersion += 1)} />
  </Card>

</Scope>
{/if}

<!-- Nodes: what stays on one machine, behind the one switcher. -->
{#if activeSection === 'nodes'}
<Scope label={nodeScope}>
  <Card
    title="Providers"
    note={selectedNodeIsServing
      ? `Sign-ins and keys on ${selectedNodeName}.`
      : `Managing ${selectedNodeName}. Its credentials stay on it.`}
  >
    {#snippet actions()}
      {#if selectedNode?.reachable && addProvider === 'closed' && selectedProviders.length > 0}
        <button class="lnk" onclick={openAddProvider}>Add a provider</button>
      {/if}
    {/snippet}
    {#if !selectedNode}
      <div class="empty">Waiting for a node to select…</div>
    {:else if !selectedNodeIsServing && !selectedNode.reachable}
      <div class="empty">{selectedNodeName} is unavailable. Its last advertised provider state is shown when it returns; no connection command is sent while it is offline.</div>
    {:else if addProvider === 'chooser'}
      <AddProviderChooser
        showCustom={selectedNodeIsServing}
        busy={busy !== ''}
        onAnthropic={() => connectBuiltin('anthropic')}
        onOpenAI={() => connectBuiltin('openai-codex')}
        onCustom={() => (addProvider = 'custom')}
        onCancel={closeAddProvider}
      />
    {:else if addProvider === 'custom'}
      <AddCustomProvider onCancel={closeAddProvider} onCreated={onCustomProviderCreated} />
    {:else if selectedProviders.length}
      <div class="rows">
        {#each selectedProviders as provider (provider.name)}
          <ProviderCard
            p={provider}
            nodeId={selectedNode.id}
            config={selectedNodeIsServing ? (cfg?.providers?.[provider.name] ?? null) : null}
            editable={selectedNodeIsServing}
            context={selectedNodeIsServing ? configContext : null}
            save={selectedNodeIsServing ? saveProvider : undefined}
          />
        {/each}
      </div>
    {:else if !selectedNodeIsServing && selectedNode.providers === undefined}
      <div class="empty">{selectedNodeName} has not advertised provider capability. It may be an older peer; update it or manage providers on that node directly.</div>
    {:else if selectedNodeIsServing}
      <div class="empty onboard">
        <p>No providers. Sessions need one.</p>
        <button class="btn p" onclick={openAddProvider}>Add a provider</button>
      </div>
    {:else}
      <div class="empty">No providers on {selectedNodeName}.</div>
    {/if}
    {#if addProviderNote}<small>{addProviderNote}</small>{/if}
    {#if probeFailure}
      <div class="acts" role="status">
        <small class="bad">{probeFailure}</small>
        <button class="lnk" onclick={retryProbe} disabled={busy !== ''}>
          {busy === 'models' ? 'Asking the harness…' : 'Retry'}
        </button>
      </div>
    {:else if modelNote}
      <div class="acts"><small>{modelNote}</small></div>
    {/if}
  </Card>

  <Plugins channels={externalChannels} />
  {#if settingsNode.node}<PeerChannels />{/if}
  <!-- None, under a trusted policy: nothing to show; New local grant is below. -->
  {#if authorityError || !authority || authority.grants.length || !authority.policy.trusted}
  <Card title="Local grants" note={`Exceptions on ${grantsNodeName} only. Consequential actions no grant matches still ask.`}>
    {#if authorityError}
      <div class="empty bad">{authorityError}</div>
    {:else if !authority}
      <div class="empty">Reading signed policy and local grants…</div>
    {:else}
      {#if !authority.policy.trusted}
        <div class="banner crit">No verified policy is active. Install a signed policy before granting consequential actions.</div>
      {/if}
      {#if authority.grants.length}
        <div class="rows">
          {#each authority.grants as item (item.id)}
            <div class:dim={item.revoked_ms !== null} class="grant">
              <b>{item.verdict} {item.action}</b>
              <span>{item.target} · {item.channel}{#if item.session_id}{' · '}<Name kind="session" id={item.session_id} href="/sessions/{item.session_id}" />{/if}{item.revision ? ` · revision ${item.revision}` : ''}{item.expires_ms ? ` · expires ${new Date(item.expires_ms).toLocaleString()}` : ''}</span>
              <small>{item.reason}</small>
              {#if item.revoked_ms !== null}
                <small>revoked</small>
              {:else if revoking === item.id}
                <div class="acts"><small>Revoke this local grant immediately? Future actions will be evaluated again.</small><button class="btn d" onclick={() => revokeGrant(item.id)} disabled={busy !== ''}>Confirm revoke</button><button class="lnk" onclick={() => (revoking = '')} disabled={busy !== ''}>Keep grant</button></div>
              {:else}
                <div class="acts"><button class="lnk d" onclick={() => (revoking = item.id)} disabled={busy !== ''}>Revoke</button></div>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    {/if}
  </Card>
  {/if}

  {#if authority}
    <Card title="New local grant" note={authority.policy.trusted ? `Signed policy v${authority.policy.version} is trusted. A local grant can't change signing keys, trust roots or a signed denial.` : undefined}>
      {#if grantConfirmation}
        <div class="grant-confirmation">
          <b>Confirm this exact local grant</b>
          <span>{grantConfirmation.verdict} {grantConfirmation.action} · {grantConfirmation.target} · channel {grantConfirmation.channel}{#if grantConfirmation.session_id}{' · '}<Name kind="session" id={grantConfirmation.session_id} />{/if}{grantConfirmation.revision ? ` · immutable revision ${grantConfirmation.revision}` : ''}{grantConfirmation.expires_ms ? ` · expires ${new Date(grantConfirmation.expires_ms).toLocaleString()}` : ''}</span>
          <small>{grantConfirmation.reason}</small>
          <div class="acts">
            <button class="btn p" onclick={saveGrant} disabled={busy !== ''}>{busy === 'authority' ? 'Saving…' : 'Confirm local grant'}</button>
            <button class="lnk" onclick={() => (grantConfirmation = null)} disabled={busy !== ''}>Edit grant</button>
          </div>
        </div>
      {:else}
        <div class="grid">
          <label><span>Action</span><select bind:value={grant.action}><option value="merge">merge</option><option value="publish">publish</option><option value="plugin_call">plugin call</option><option value="deploy">deploy</option><option value="terminal">terminal</option><option value="fetch">fetch</option></select></label>
          <label><span>Decision</span><select bind:value={grant.verdict}><option value="ask">ask · safe default</option><option value="allow">allow</option><option value="deny">deny</option></select></label>
          <label><span>Resource type</span><select bind:value={grantResource}><option value="repository">pull or merge request</option><option value="deployment">GitLab deployment</option><option value="plugin">consequential plugin call</option><option value="advanced">advanced canonical target</option></select></label>
          <label><span>Channel scope</span><input bind:value={grant.channel} placeholder={store.node?.default_channel ?? 'personal'} /></label>
          <label class="wide"><span>Exact target</span><input bind:value={grant.target} placeholder={grantTargetHint} spellcheck="false" /><small>One identifier; the grant matches only this.</small></label>
          <label class="wide"><span>Reason</span><input bind:value={grant.reason} placeholder="why this exact scoped action is needed" /></label>
        </div>
        <details class="advanced-grant">
          <summary>Advanced scope and expiry</summary>
          <div class="grid">
            <label><span>Session (optional)</span><input bind:value={grant.session_id} placeholder="limit to one session id" /></label>
            <label><span>Immutable revision (optional)</span><input bind:value={grant.revision} placeholder="commit SHA" /><small>Required to allow merge, publish or deploy.</small></label>
            <label><span>Expires at (optional)</span><input type="datetime-local" value={grant.expires_ms ? new Date(grant.expires_ms).toISOString().slice(0, 16) : ''} onchange={(event) => grant.expires_ms = event.currentTarget.value ? Date.parse(event.currentTarget.value) : null} /></label>
          </div>
        </details>
        {#if grant.action === 'terminal'}
          <p class="why">Target: <code>terminal:&lt;session id&gt;:&lt;workspace path&gt;</code>. Session required. <Help label="About terminal grants">Opens a shell in that session's workspace. Commands typed there run without further decisions; the node records the shell, where, and traffic volume only.</Help></p>
        {/if}
        {#if grant.action === 'fetch'}
          <p class="why">Target: a URL pattern (<code>https://docs.rs/*</code>) or a host (<code>*.python.org</code>), with <code>*</code> the only wildcard. <Help label="About fetch grants">The channel's fetch allow list: an allowed pattern lets web_fetch fetch what it covers without asking, a denied one refuses it. A signed policy denial still wins.</Help></p>
        {/if}
        <div class="acts"><button class="btn p" onclick={reviewGrant} disabled={busy !== ''}>Review grant</button><small>Empty channel: node default.</small></div>
      {/if}
    </Card>
  {/if}  {#if settingsNode.node}
    <PeerConfig />
    <PeerConfig only="repo" />
    <NodeRestart />
    <Card title="Kept on {selfName}" scope={selfName} note="These read or run files on the serving node's own machine, so they are changed there and never from another node.">
      <p class="dim">Operator access, your own harness, MCP servers, the runtime boundary, the service, data held and volumes. <button class="lnk" onclick={() => settingsNode.pick('')}>Switch to {selfName}</button></p>
    </Card>
  {:else}
  <Card title="Operator access" note="For reaching this node from another device. Rotating it signs out every other client.">
    <label class="field">
      <span>Address other devices use</span>
      <input bind:value={publicUrl} placeholder="https://node.tailnet.ts.net" spellcheck="false" />
    </label>
    {#if rotatingToken}
      <div class="grant-confirmation"><b>Create or replace operator access?</b><span>Other signed-in browsers and desktop clients lose access. The replacement is shown only here; save it immediately.</span><div class="acts"><button class="btn d" onclick={confirmIssueToken} disabled={busy !== ''}>{busy === 'token' ? 'Creating…' : 'Confirm new token'}</button><button class="lnk" onclick={() => (rotatingToken = false)} disabled={busy !== ''}>Cancel</button></div></div>
    {:else}
      <div class="acts"><button class="btn" onclick={() => (rotatingToken = true)} disabled={busy !== ''}>Create or rotate token</button></div>
    {/if}
    {#if issued}
      <div class="issued"><p>{issued.applied ? 'Token created. Save it before leaving this page.' : 'Replacement prepared; activation is not confirmed. Keep this token until access is verified.'}</p><div class="qr">{@html issued.svg}</div><code>{issued.token}</code></div>
    {/if}
  </Card>

  <Card title="Your own harness" note="Connect a terminal harness to this node's tools. It runs outside the isolation boundary and gets no credentials.">
    {#if !cfg && configError}
      <small>Unknown: <code>node.toml</code> unreadable. See Nodes › Configuration.</small>
    {:else if !cfg}
      <small>Loading…</small>
    {:else if !cfg.external.enabled}
      <small>Off. Enable <a href="#nodes">Configuration</a> › <code>[external]</code>, then restart.</small>
    {:else if externalChannels.length === 0}
      <small>Create a shared channel first.</small>
    {:else}
      <div class="mcp">
        {#each externalChannels as name (name)}
          <div class="ext">
            <code>claude mcp add-json --scope user tracon-{name} '{JSON.stringify({ type: 'http', url: `${origin}/mcp/external/${name}`, headersHelper: 'tracon external lane' })}'</code>
            <div class="acts">
              {#if externalStopped.has(name)}
                <span class="chip bad">broker access stopped</span>
                <button class="lnk" onclick={() => setExternalStopped(name, false)} disabled={busy !== ''}>Start broker access</button>
              {:else if stoppingExternal === name}
                <small>Refuse all external calls on {name}?</small>
                <button class="btn d" onclick={() => setExternalStopped(name, true)} disabled={busy !== ''}>Stop broker access</button>
                <button class="lnk" onclick={() => (stoppingExternal = '')} disabled={busy !== ''}>Cancel</button>
              {:else}
                <button class="lnk d" onclick={() => (stoppingExternal = name)} disabled={busy !== ''}>Stop broker access</button>
              {/if}
            </div>
          </div>
        {/each}
      </div>
      <small
        >Reporting tools <Help label="About reporting tools"
          ><code>submit_report</code> sends a report; <code>report_status</code> reads its feedback. <code>report_issue</code> drafts an
          issue against tracon; <code>issue_report_status</code> follows it.</Help
        >{#if !local} · from another machine add <code>--header "Authorization: Bearer &lt;operator token&gt;"</code>{/if}</small
      >
    {/if}
  </Card>  <McpServers />  <Maintenance onchecked={checked}>
    {#snippet boundary()}
      <div class="acts">
        <span class="chip" class:bad={refused && !store.node?.reconciling}>{store.node?.reconciling ? 'setting up' : store.node?.state ?? '…'}</span>
      </div>
      {#if refused && store.node}
        <p class="why"><b>{store.node.failed_check}: {store.node.failed_detail}</b>{#if !store.node.reconciling}<i>{remedy(store.node.failed_check)}</i>{/if}</p>
      {/if}
      <!-- Off the rail, which shows a light rather than this sentence. -->
      {#if store.awake?.error}
        <p class="why"><b>Cannot keep this machine awake: {store.awake.error}</b><i>A sleep interrupts live sessions.</i></p>
      {/if}
      {#if checks}<ul class="checks">{#each checks as c (c.id)}<li><span class="chip" class:bad={!c.ok && !c.pending} class:warn={c.pending}>{c.ok ? 'ok' : c.pending ? 'pending' : 'fail'}</span> {c.id} · <small>{c.detail}</small></li>{/each}</ul>{/if}
      {#each sandboxes as p (p.provider)}
        {#if p.elsewhere}
          <p class="dim">Capabilities · {p.provider}{p.verified ? '' : ' · unavailable'} <Help label="About {p.provider}">What this provider promises of every sandbox it makes, and how each is reached. Placement holds sessions to these: each sandbox's isolation is read back from {p.provider} and checked against what its work requires before anything is sent in.</Help></p>
        {:else}
          <p class="dim">Capabilities · {p.provider}{p.verified ? '' : ' · not verified'} <Help label="About capabilities">What this runtime's checks show it can promise a session, by the check each rests on. Reported only: sessions are not placed by them yet.</Help></p>
        {/if}
        <ul class="checks">
          {#if p.elsewhere}
            {#each elsewhereLines(p.elsewhere) as e (e.label)}
              <li><span class="chip" class:off={e.tone === 'off'} class:warn={e.tone === 'warn'} class:bad={e.tone === 'bad'}>{e.label}</span> {e.text}{#if e.detail} · <small>{e.detail}</small>{/if}</li>
            {/each}
          {/if}
          {#if roomLine(p.room)}
            {@const r = roomLine(p.room)!}
            <li><span class="chip" class:off={r.tone === 'off'} class:warn={r.tone === 'warn'}>{r.label}</span> {r.text}{#if r.detail} · <small>{r.detail}</small>{/if}</li>
          {/if}
          {#each p.lines as l (l.capability)}
            <li><span class="chip" class:off={capabilityTone(l) === 'off'} class:warn={capabilityTone(l) === 'warn'}>{capabilityName(l.capability)}</span> {l.value ?? 'not established'} · <small>{l.detail}</small></li>
          {/each}
        </ul>
      {/each}
      {#if store.node && nodeHarnesses(store.node).length}
        <p class="dim">Harnesses <Help label="About harnesses">A session runs the harness its model's credential allows. The default breaks ties. Each version is the one the node's verified harness bundle names; every sandbox checks it again as it starts.</Help></p>
        <ul class="checks">
          {#each nodeHarnesses(store.node) as h (h.id)}
            <li>
              <span class="chip" class:bad={h.mismatch} class:warn={h.image_state === 'stale' || h.image_state === 'missing'} class:off={!h.mismatch && h.image_state === 'unknown'}>{h.id}</span>
              {#if h.default}<em class="tag">default</em>{/if}
              <small>pinned {h.pinned || 'image default'} · bundle {h.found ?? 'not installed yet'} · {imageNote(h)}</small>
              {#if h.mismatch}<small class="crit">Sessions on {h.id} are refused until the harness bundle carries {h.pinned}.</small>{/if}
            </li>
          {/each}
        </ul>
      {/if}
    {/snippet}
  </Maintenance>

  <DataHeld />
  <ServiceVolumes />
    <ConfigForm onsaved={loadConfig} />
  {/if}
</Scope>
{/if}

<!-- This device: this browser, and the app it runs in. -->
{#if activeSection === 'device'}
<Scope label="this device">
  <Card title="Appearance" note="This browser only.">
    <Segmented
      label="Colour scheme"
      value={theme}
      options={themes.map((t) => ({ value: t, label: t === 'auto' ? 'Match system' : t === 'light' ? 'Light' : 'Dark' }))}
      onchange={chooseTheme}
    />
  </Card>

  <Navigation />

  <Notifications />

  {#if desktopPrefs}
    <Card title="Desktop app" note="How the app behaves on this machine. Stored beside node.toml.">
      <div class="toggles">
        <Toggle checked={desktopPrefs.open_window_at_launch} title="Open the window at launch" hint="Off: menu bar only." onchange={(on) => setDesktopPref({ open_window_at_launch: on })} />
        {#if desktopSetup?.platform !== 'linux'}
          <Toggle checked={desktopPrefs.cmd_q_quits} title="⌘Q quits" hint="Off: closes to the menu bar." onchange={(on) => setDesktopPref({ cmd_q_quits: on })} />
          <Toggle checked={desktopPrefs.hide_dock_when_closed} title="Hide the dock icon while closed" onchange={(on) => setDesktopPref({ hide_dock_when_closed: on })} />
        {/if}
      </div>
      <p class="hint">Show or hide: <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>T</kbd></p>
      {#if desktopPrefsError}<small class="bad">{desktopPrefsError}</small>{/if}
    </Card>
  {/if}

  {#if desktopUpdate || desktopSetup}
    <Card title="Version &amp; updates" note="The desktop app, the node it runs, and the tracon command line on this machine.">
      <dl class="facts">
        {#if desktopUpdate}
          <div>
            <dt>App</dt>
            <dd>
              v{desktopUpdate.current_version} ·
              {#if desktopUpdate.state === 'current'}
                up to date
              {:else if desktopUpdate.state === 'available'}
                v{desktopUpdate.available_version} is ready to install
              {:else if desktopUpdate.state === 'failed'}
                <span class="bad">{desktopUpdate.message || desktopUpdateError}</span>
              {:else if desktopUpdate.state === 'unsupported'}
                {desktopUpdate.message}
              {:else if desktopUpdate.state === 'checking'}
                checking the latest release…
              {:else if desktopUpdate.state === 'downloading'}
                downloading and verifying the update…
              {:else}
                not checked yet
              {/if}
            </dd>
          </div>
        {/if}
        {#if desktopSetup}
          <div><dt>Node</dt><dd>{desktopSetup.node_version ? `v${desktopSetup.node_version} · ` : ''}{nodeOwnerSummary(desktopSetup)}</dd></div>
          <div><dt>CLI</dt><dd>{desktopSetup.cli_version ? `v${desktopSetup.cli_version}` : 'not installed'}</dd></div>
        {/if}
      </dl>
      {#if desktopSetup?.service_failing}
        <p class="why"><b>The node keeps exiting under the service</b><i>{desktopSetup.service_error ?? 'It left no reason in its log; `tracon service status` shows what the supervisor saw.'}</i></p>
      {/if}
      {#if desktopSetupError}<small class="bad">{desktopSetupError}</small>{/if}
      <div class="acts">
        {#if desktopAction}<button class="btn p" onclick={runDesktopUpdate} disabled={desktopAction.disabled}>{desktopAction.label}</button>{/if}
        {#if desktopSetup && offersRecoveryRestart(desktopSetup)}<button class="btn" class:p={desktopSetup.service_failing} disabled={desktopBusy} onclick={() => runDesktop(restartDesktopNode)}>{desktopBusy ? 'Working…' : 'Restart node'}</button>{/if}
        {#if desktopSetup?.sidecar_version && desktopSetup.cli_version !== desktopSetup.sidecar_version}<button class="btn" disabled={desktopBusy} onclick={() => runDesktop(installDesktopCli)}>Install CLI v{desktopSetup.sidecar_version}</button>{/if}
      </div>
    </Card>
  {/if}
</Scope>
{/if}
</div>
{/key}

<style>
  .scan {
    margin-left: auto;
    align-self: center;
  }
  .panel {
    display: grid;
    gap: 12px;
    align-content: start;
    min-width: 0;
  }
  .panel:focus {
    outline: none;
  }

  .section-nav {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    position: sticky;
    top: 0;
    z-index: 3;
    background: var(--bg);
    padding: 2px 0 8px;
    border-bottom: 1px solid var(--rule);
  }
  .section-nav a {
    flex: 0 0 auto;
    min-height: 36px;
    display: inline-flex;
    align-items: center;
    padding: 0 12px;
    border-radius: 4px;
    color: var(--ink2);
    font: 500 13px var(--sans);
    text-decoration: none;
  }
  .section-nav a:hover,
  .section-nav a.on,
  .section-nav a:focus-visible {
    color: var(--ink);
    background: var(--s2);
  }
  .rows {
    display: grid;
    gap: 6px;
  }
  .empty.onboard {
    display: grid;
    gap: 14px;
    justify-items: center;
  }
  .empty.onboard p {
    margin: 0;
    max-width: 46ch;
  }
  .grid {
    display: grid;
    gap: 14px 16px;
    grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
    align-items: start;
  }
  .grid .wide {
    grid-column: 1 / -1;
  }
  /* A .toggle is @tracon/ui's switch, laid out by base.css. */
  label:not(.toggle),
  .field {
    display: grid;
    gap: 5px;
    align-content: start;
    min-width: 0;
  }
  .field {
    max-width: 560px;
  }
  label:not(.toggle) > span,
  .field > span {
    font: 500 11px var(--mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--ink2);
  }
  input:not([type='checkbox']),
  select {
    background: var(--s2);
    border: 0;
    border-radius: 4px;
    color: var(--ink);
    padding: 8px 10px;
    font: 13.5px var(--sans);
    min-width: 0;
    min-height: 36px;
  }
  input:disabled,
  select:disabled {
    opacity: 0.5;
  }
  small {
    font-size: 12.5px;
    color: var(--dim);
  }
  .acts {
    display: flex;
    gap: 8px 12px;
    align-items: center;
    flex-wrap: wrap;
  }
  .inline-form {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
  }
  .inline-form input {
    flex: 0 1 280px;
  }

  .scope-line {
    margin: -4px 0 12px;
    font-size: 12.5px;
    color: var(--dim);
  }

  /* This device: .segmented, .toggles and .toggle are @tracon/ui's (base.css). */
  .hint {
    margin: 0;
    font-size: 12.5px;
    color: var(--dim);
  }
  .facts {
    margin: 0;
    display: grid;
    gap: 6px;
  }
  .facts div {
    display: grid;
    grid-template-columns: 80px minmax(0, 1fr);
    gap: 12px;
  }
  .facts dt {
    font: 12px var(--mono);
    color: var(--dim);
  }
  .facts dd {
    margin: 0;
    color: var(--ink2);
    overflow-wrap: anywhere;
  }

  /* Channels */
  .channel-table {
    display: grid;
  }
  .ch {
    display: grid;
    grid-template-columns: minmax(100px, 180px) repeat(3, minmax(0, 1fr)) minmax(110px, auto);
    gap: 12px 16px;
    align-items: center;
    padding: 10px 0;
    border-top: 1px solid var(--rule);
  }
  .ch.head {
    padding: 0 0 6px;
    border-top: 0;
    font: 500 11px var(--mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--ink2);
  }
  .ch .phase {
    display: none;
  }
  .ch :global(.mp input) {
    background: var(--s2);
  }
  .ch .nm {
    font: 500 13.5px var(--sans);
    color: var(--ink);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .ch .end {
    display: flex;
    gap: 12px;
    align-items: baseline;
    justify-content: flex-end;
    flex-wrap: wrap;
  }
  .ch .end small {
    color: var(--ok);
    font: 11.5px var(--mono);
  }
  .ch .exh {
    grid-column: 2 / -1;
    display: flex;
    flex-wrap: wrap;
    gap: 8px 16px;
    align-items: end;
  }
  .ch .exh label {
    display: grid;
    gap: 4px;
    min-width: 0;
    flex: 1 1 220px;
  }
  .ch .exh label > span {
    font: 11px var(--mono);
    color: var(--ink2);
  }
  .ch .exh select {
    background: var(--s2);
    color: var(--ink);
    border: 1px solid var(--rule);
    border-radius: 6px;
    padding: 6px 8px;
    font: 13px var(--sans);
    max-width: 100%;
  }
  .ch .exh .note {
    color: var(--dim);
    font: 11.5px var(--mono);
  }
  .ch.off {
    grid-template-columns: minmax(100px, 180px) minmax(0, 1fr) auto;
    color: var(--dim);
  }
  .ch .note {
    font: 12px var(--mono);
    color: var(--dim);
  }
  .ch .note.crit {
    color: var(--crit);
  }

  /* Policies */
  .grant-confirmation {
    display: grid;
    gap: 6px;
    border-left: 3px solid var(--wait);
    border-radius: 4px;
    background: var(--s2);
    padding: 10px 12px;
    color: var(--ink2);
    font: 12.5px var(--mono);
  }
  .advanced-grant {
    display: grid;
    gap: 10px;
  }
  .advanced-grant summary {
    cursor: pointer;
    color: var(--acc);
    font: 500 13px var(--sans);
  }
  .advanced-grant[open] summary {
    margin-bottom: 10px;
  }
  .grant {
    display: grid;
    gap: 3px;
    background: var(--s2);
    border-radius: 4px;
    padding: 10px 12px;
    font: 12.5px var(--mono);
    color: var(--ink2);
  }
  .grant b {
    color: var(--ink);
    font: 500 13.5px var(--sans);
  }
  .grant.dim {
    opacity: 0.6;
  }

  /* Maintenance */
  .mcp {
    display: grid;
    gap: 6px;
  }
  .ext {
    display: grid;
    gap: 4px;
  }
  .mcp code {
    font: 12px var(--mono);
    color: var(--ink);
    background: var(--s2);
    padding: 6px 8px;
    border-radius: 4px;
    word-break: break-all;
  }
  .why {
    margin: 0;
    font: 12.5px var(--mono);
    color: var(--crit);
  }
  .why b {
    font-weight: 400;
    display: block;
  }
  .why i {
    font-style: normal;
    color: var(--ink2);
    display: block;
    margin-top: 3px;
  }
  .checks,
  .log {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 4px;
    font: 12.5px var(--mono);
  }
  .log li {
    color: var(--ink2);
  }
  .log li.bad {
    color: var(--crit);
  }
  /* What the mismatch stops, on its own line under the harness. */
  .checks small.crit {
    display: block;
    color: var(--crit);
  }
  .issued {
    display: grid;
    gap: 8px;
    justify-items: start;
  }
  .issued p {
    margin: 0;
    color: var(--wait);
    font: 12.5px var(--mono);
  }
  .qr :global(svg) {
    width: 180px;
    height: 180px;
    background: #fff;
    padding: 8px;
    border-radius: 4px;
  }
  .issued code {
    font: 12px var(--mono);
    color: var(--ink);
    background: var(--s2);
    padding: 6px 8px;
    border-radius: 4px;
    word-break: break-all;
  }
  /* Mesh */
  .hub {
    display: grid;
    grid-template-columns: 3px minmax(120px, 200px) minmax(0, 1fr) auto;
    gap: 0 14px;
    background: var(--s2);
    border-radius: 4px;
    padding: 11px 14px 11px 0;
    overflow: hidden;
  }
  .hub .bar {
    align-self: stretch;
    border-radius: 2px 0 0 2px;
    background: var(--ok);
  }
  .hub.off .bar {
    background: var(--dim);
  }
  .hub .nm {
    font-weight: 600;
    min-width: 0;
  }
  .hub .nm small {
    display: block;
    font: 11.5px var(--mono);
    color: var(--dim);
    font-weight: 400;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .hub .st {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font: 12.5px var(--mono);
    color: var(--ink2);
    min-width: 0;
  }
  .hub .st span {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 100%;
  }
  .hub .st .l.off {
    color: var(--dim);
  }
  .hub .st .l.bad {
    color: var(--crit);
    white-space: normal;
  }
  .hub .end {
    align-self: center;
    display: flex;
    flex-direction: column;
    gap: 4px;
    align-items: flex-end;
    text-align: right;
    max-width: 260px;
  }
  .hub .end .note {
    font: 11.5px var(--mono);
  }
  .hub .end .note.crit {
    color: var(--crit);
  }
  .pairing,
  .first-node-body,
  .mesh-result {
    display: grid;
    gap: 8px;
  }
  .first-node {
    border-top: 1px solid var(--rule);
    padding-top: 10px;
    margin-top: 4px;
  }
  .first-node summary {
    cursor: pointer;
    color: var(--acc);
    font: 500 13px var(--sans);
  }
  .first-node-body {
    margin-top: 10px;
  }
  .mesh-result {
    background: var(--s2);
    border-radius: 4px;
    padding: 10px;
    color: var(--ink2);
    font-size: 12.5px;
  }
  .mesh-result b {
    color: var(--ok);
    font-weight: 500;
  }
  .mesh-result ol {
    margin: 0;
    padding-left: 20px;
  }
  .copy-value {
    display: flex;
    gap: 10px;
    align-items: baseline;
  }
  small.good {
    color: var(--ok);
  }
  .bad,
  small.bad {
    color: var(--crit);
  }

  /* Three model pickers don't fit beside the name below this width: the
     name and its actions take the first row, the pickers the second. */
  @media (max-width: 1000px) {
    .ch:not(.off) {
      grid-template-columns: repeat(3, minmax(0, 1fr));
    }
    .ch:not(.off) .nm {
      grid-column: 1 / 3;
    }
    .ch:not(.off) .end {
      grid-row: 1;
      grid-column: 3;
    }
    .ch.head {
      display: none;
    }
    .ch .phase {
      display: block;
    }
    .ch .exh {
      grid-column: 1 / -1;
    }
  }
  @media (max-width: 700px) {
    .section-nav {
      flex-wrap: nowrap;
      overflow-x: auto;
      scrollbar-width: none;
    }
    .section-nav::-webkit-scrollbar {
      display: none;
    }
    .section-nav a {
      min-height: 44px;
    }
    .grid .wide {
      grid-column: auto;
    }
    .ch,
    .ch:not(.off),
    .ch.off {
      grid-template-columns: minmax(0, 1fr);
      gap: 8px;
    }
    .ch:not(.off) .nm,
    .ch:not(.off) .end {
      grid-row: auto;
      grid-column: auto;
    }
    .ch.head {
      display: none;
    }
    .ch .phase {
      display: block;
    }
    .ch .end {
      justify-content: flex-start;
    }
    .ch .exh {
      grid-column: auto;
    }
    .hub {
      grid-template-columns: 3px minmax(0, 1fr);
      gap: 4px 12px;
    }
    .hub .st,
    .hub .end {
      grid-column: 2;
      align-items: flex-start;
      text-align: left;
    }
  }
</style>
