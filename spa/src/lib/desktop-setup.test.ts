import { expect, test } from 'bun:test'
import { blocked, canRestartNode, nodeOwnerSummary, offersRecoveryRestart, setupSteps, type SetupStatus } from './desktop-setup'

const fresh: SetupStatus = {
  platform: 'macos',
  owner: 'none',
  node_version: null,
  sidecar_version: '0.15.0',
  cli_version: null,
  cli_path: '/Users/op/.local/bin/tracon',
  path_hint: null,
  service_installed: false,
  service_running: false,
  service_failing: false,
  service_error: null,
  boundary: [
    { id: 'container', title: 'Apple container', detail: 'Found at `/usr/local/bin/container`.', done: true, blocking: true },
    { id: 'services', title: 'container services', detail: 'Running.', done: true, blocking: true },
  ],
}

const byId = (s: SetupStatus) => Object.fromEntries(setupSteps(s).map((x) => [x.id, x]))

test("the runtime's steps come first, as the app words them, then the service and the CLI", () => {
  const steps = setupSteps(fresh)
  expect(steps.map((s) => s.id)).toEqual(['container', 'services', 'service', 'cli'])
  expect(steps[0].title).toBe('Apple container')
  expect(byId(fresh).service.done).toBe(false)
  expect(blocked(steps)).toBe(false)
})

test('a runtime step not done blocks setup, and one the app can look at again offers to', () => {
  const stopped: SetupStatus = {
    ...fresh,
    boundary: [
      fresh.boundary[0],
      {
        id: 'services',
        title: 'container services',
        detail: 'Not running.',
        command: 'container system start --enable-kernel-install',
        reason: 'apiserver is not running',
        done: false,
        blocking: true,
        retry: true,
      },
    ],
  }
  expect(blocked(setupSteps(stopped))).toBe(true)
  expect(byId(stopped).services.retry).toBe(true)
  expect(byId(stopped).services.reason).toBe('apiserver is not running')
})

test('a node that declares no runtime needs none: one done step in its words, nothing blocked', () => {
  const none = setupSteps({
    ...fresh,
    platform: 'linux',
    boundary: [{ id: 'runtime', title: 'Runtime', detail: 'no runtime: this node runs no sandboxes', done: true, blocking: false }],
  })
  expect(none.map((s) => s.id)).toEqual(['runtime', 'service', 'cli'])
  expect(none[0].detail).toBe('no runtime: this node runs no sandboxes')
  expect(blocked(none)).toBe(false)
})

test('everything done under the service', () => {
  const done = setupSteps({
    ...fresh,
    owner: 'service',
    node_version: '0.15.0',
    service_installed: true,
    service_running: true,
    cli_version: '0.15.0',
  })
  expect(done.every((s) => s.done)).toBe(true)
})

test('a node someone else runs is not the service, and says so', () => {
  const s = byId({ ...fresh, owner: 'foreign', node_version: '0.14.0' })
  expect(s.service.done).toBe(false)
  expect(s.service.detail).toContain('Stop it')
})

test('an older CLI and a PATH that misses it are both left to do', () => {
  expect(byId({ ...fresh, cli_version: '0.14.0' }).cli.detail).toContain('v0.14.0')
  const hinted = byId({ ...fresh, cli_version: '0.15.0', path_hint: 'export PATH="/Users/op/.local/bin:$PATH"' })
  expect(hinted.cli.done).toBe(false)
  expect(hinted.cli.command).toContain('.local/bin')
})

test('a service whose node keeps exiting says why, and can be restarted', () => {
  const failing: SetupStatus = {
    ...fresh,
    platform: 'linux',
    boundary: [{ id: 'podman', title: 'Podman', detail: 'Found at `/usr/bin/podman`.', done: true, blocking: true }],
    service_installed: true,
    service_failing: true,
    service_error: 'the `omp` harness was removed at the OpenCode cutover.',
  }
  const s = byId(failing)
  expect(s.service.done).toBe(false)
  expect(s.service.detail).toContain('keeps exiting')
  expect(s.service.reason).toContain('`omp` harness was removed')
  expect(nodeOwnerSummary(failing)).toBe('keeps exiting under the service')
  expect(canRestartNode(failing)).toBe(true)

  // Failing with nothing in the log: point at the supervisor instead.
  const silent = byId({ ...failing, service_error: null })
  expect(silent.service.reason).toBeUndefined()
  expect(silent.service.command).toBe('tracon service status')

  // Merely not answering yet is not failing.
  const starting = byId({ ...failing, service_failing: false, service_error: null })
  expect(starting.service.detail).toBe('Installed, but the node is not answering.')
  expect(nodeOwnerSummary({ ...failing, service_failing: false })).toBe('not answering under the service')
})

test('restart is offered whenever the unit is installed, and only then', () => {
  expect(canRestartNode(fresh)).toBe(false)
  expect(nodeOwnerSummary(fresh)).toBe('not running')
  const running: SetupStatus = { ...fresh, owner: 'service', service_installed: true, service_running: true }
  expect(canRestartNode(running)).toBe(true)
  expect(nodeOwnerSummary(running)).toBe('runs under the service')
  // Not a failure reason when nothing is failing, even if one was sent.
  expect(byId({ ...running, service_error: 'stale' }).service.reason).toBeUndefined()
})

test('Settings offers the app restart only while the node does not answer', () => {
  // A healthy node under its unit is restarted from Settings › Nodes › Restart.
  const healthy: SetupStatus = { ...fresh, owner: 'service', service_installed: true, service_running: true }
  expect(offersRecoveryRestart(healthy)).toBe(false)
  // No unit: nothing for the app to restart.
  expect(offersRecoveryRestart(fresh)).toBe(false)
  expect(offersRecoveryRestart({ ...fresh, owner: 'none', service_installed: false })).toBe(false)
  // Installed and not answering, or keeps exiting.
  expect(offersRecoveryRestart({ ...fresh, owner: 'none', service_installed: true })).toBe(true)
  expect(offersRecoveryRestart({ ...healthy, service_failing: true })).toBe(true)
})
