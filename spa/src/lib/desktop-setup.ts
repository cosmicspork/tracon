import { invoke, isTauri } from '@tauri-apps/api/core'

export interface SetupStatus {
  platform: 'macos' | 'linux'
  owner: 'none' | 'service' | 'migrated' | 'foreign'
  node_version: string | null
  sidecar_version: string | null
  cli_version: string | null
  cli_path: string | null
  path_hint: string | null
  service_installed: boolean
  service_running: boolean
  // Installed, and the node keeps exiting under it.
  service_failing: boolean
  // What the node said as it exited, while it is failing.
  service_error: string | null
  // The runtime's steps, worded by the app beside what finds the runtime
  // this machine runs, or one done step in the node's own words when the
  // node that answers declares no runtime.
  boundary: SetupStep[]
}

export interface SetupStep {
  id: string
  title: string
  /** A sentence; a path in it is between backticks, and is shown as code. */
  detail: string
  command?: string
  href?: string
  // What the link is to.
  hrefLabel?: string
  // Why it is not working, in the node's own words.
  reason?: string
  done: boolean
  // Nothing after it can work until it is done.
  blocking: boolean
  // Looking again can change it, so the page offers to.
  retry?: boolean
}

function serviceStep(s: SetupStatus): SetupStep {
  const manager = s.platform === 'macos' ? 'launchd' : 'systemd'
  const step = { id: 'service' as const, title: 'Background service', done: false, blocking: false }
  const reason = s.service_failing ? (s.service_error ?? undefined) : undefined
  switch (s.owner) {
    case 'service':
      return {
        ...step,
        done: true,
        detail: `The node${s.node_version ? ` v${s.node_version}` : ''} runs under ${manager} and keeps running when this app quits.`,
      }
    case 'foreign':
      return { ...step, reason, detail: 'A node you started yourself is answering. Stop it, then install the service here.' }
    case 'migrated':
      return {
        ...step,
        detail: 'The node is running inside this app, as earlier versions ran it. Installing the service moves it there; running sessions end.',
      }
    case 'none':
      if (s.service_failing) {
        return reason
          ? { ...step, reason, detail: 'Installed, but the node keeps exiting. The last thing it said:' }
          : { ...step, detail: 'Installed, but the node keeps exiting.', command: 'tracon service status' }
      }
      return s.service_installed
        ? { ...step, detail: 'Installed, but the node is not answering.', command: 'tracon service status' }
        : { ...step, detail: `Runs the node under ${manager} at login, whether or not this app is open.` }
  }
}

function cliStep(s: SetupStatus): SetupStep {
  const step = { id: 'cli' as const, title: 'Command line', blocking: false }
  if (s.cli_version === null) {
    return { ...step, done: false, detail: `Installs tracon at \`${s.cli_path ?? '~/.local/bin/tracon'}\` for your terminal and the service.` }
  }
  if (s.sidecar_version && s.cli_version !== s.sidecar_version) {
    return { ...step, done: false, detail: `\`${s.cli_path}\` is v${s.cli_version}; this app carries v${s.sidecar_version}.` }
  }
  if (s.path_hint) {
    return { ...step, done: false, detail: 'Installed, but your shell does not look there. Add this to your shell profile:', command: s.path_hint }
  }
  return { ...step, done: true, detail: `v${s.cli_version} at \`${s.cli_path}\`.` }
}

export function setupSteps(s: SetupStatus): SetupStep[] {
  return [...s.boundary, serviceStep(s), cliStep(s)]
}

// One line for Settings: who runs the node, or why nothing is.
export function nodeOwnerSummary(s: SetupStatus): string {
  switch (s.owner) {
    case 'service':
      return 'runs under the service'
    case 'migrated':
      return 'runs inside the app; restart the app to move it under the service'
    case 'foreign':
      return 'started outside the app'
    case 'none':
      if (!s.service_installed) return 'not running'
      return s.service_failing ? 'keeps exiting under the service' : 'not answering under the service'
  }
}

// The unit is the app's to restart whether or not its node answers: a node
// that will not start is exactly when the restart is wanted, and nothing
// that needs the node (its admin surface) can offer it then.
export const canRestartNode = (s: SetupStatus) => s.service_installed

// Settings offers the app's restart only as the recovery path: while the
// node does not answer, or keeps exiting under its unit. A node that answers
// is restarted from Settings › Nodes › Restart, which drains work first.
export const offersRecoveryRestart = (s: SetupStatus) => canRestartNode(s) && (s.owner === 'none' || s.service_failing)

export function blocked(steps: SetupStep[]): boolean {
  return steps.some((s) => s.blocking && !s.done)
}

export const setupStatus = () => invoke<SetupStatus>('desktop_setup_status')
export const installService = () => invoke<SetupStatus>('desktop_install_service')
export const installCli = () => invoke<SetupStatus>('desktop_install_cli')
export const restartNode = () => invoke<SetupStatus>('desktop_restart_node')
export const openNode = () => invoke<void>('desktop_open_node')
export const inDesktopApp = () => typeof window !== 'undefined' && isTauri()
