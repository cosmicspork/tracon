import { describe, expect, test } from 'bun:test'
import { capabilityName, capabilityTone, loadLines, memoryWords, roomLine, roomWords } from './capabilities'

const line = (value: string | null) => ({ capability: 'route', value, check: 'network_isolated', detail: '' })

describe('capabilities', () => {
  test('names capabilities as words', () => {
    expect(capabilityName('runtime_socket')).toBe('runtime socket')
    expect(capabilityName('image_identity')).toBe('image identity')
    expect(capabilityName('tier')).toBe('tier')
  })

  test('marks what was not established and what is a caution', () => {
    expect(capabilityTone(line(null))).toBe('off')
    expect(capabilityTone(line('unverified'))).toBe('warn')
    expect(capabilityTone(line('provider-open'))).toBe('warn')
    expect(capabilityTone(line('present'))).toBe('warn')
    expect(capabilityTone(line('provider'))).toBe('warn')
    expect(capabilityTone(line('node-only'))).toBe('')
  })
})

describe("a cluster's room", () => {
  const full = { free_cpu: 763, free_memory: 660602880, needs_cpu: 1250, needs_memory: 1610612736, fits: false }
  test('says what it has free and what a session and its checks need', () => {
    expect(roomWords(full)).toBe('the cluster has 630 Mi free, a session and its checks need 1.5 Gi')
    expect(roomWords({ ...full, free_memory: 4 * 1024 ** 3, free_cpu: 500 })).toBe(
      'the cluster has 0.5 CPU free, a session and its checks need 1.25 CPU',
    )
    expect(roomWords({ ...full, free_memory: 4 * 1024 ** 3, free_cpu: 2000, fits: true })).toBe(
      'the cluster has 4 Gi and 2 CPU free; a session and its checks need 1.5 Gi and 1.25 CPU',
    )
    expect(roomWords({ ...full, free_memory: 0, free_cpu: 0, fits: true, awaits_node: true })).toBe(
      "the sandbox pool has no node now, and the cluster's autoscaler adds one when a pod asks; a session and its checks need 1.5 Gi and 1.25 CPU",
    )
    expect(roomLine({ ...full, free_memory: 0, free_cpu: 0, fits: true, awaits_node: true })).toMatchObject({
      tone: '',
      text: 'room for a session',
    })
    expect(roomWords({ running: 2, limit: 4 })).toBe('')
    expect(roomWords(null)).toBe('')
    expect(memoryWords(512 * 1024 * 1024)).toBe('512 Mi')
  })

  test('says why it was not read, and a pod the scheduler refused', () => {
    expect(roomWords({ unread: 'the node may not read node n1' })).toBe("its room was not read: the node may not read node n1")
    expect(roomWords({ fits: false, unschedulable: 'could not be scheduled: 0/1 nodes are available' })).toBe(
      'its pod could not be scheduled: 0/1 nodes are available',
    )
  })

  test('is a line beside the runtime capabilities', () => {
    expect(roomLine(full)).toEqual({
      label: 'room',
      tone: 'warn',
      text: 'full',
      detail: 'the cluster has 630 Mi free, a session and its checks need 1.5 Gi: a new session is refused',
    })
    expect(roomLine({ unread: 'forbidden' })?.tone).toBe('off')
    expect(roomLine(undefined)).toBeNull()
  })
})

describe("this node's machine", () => {
  test('shows sessions and checks against their limits, not a room', () => {
    expect(loadLines(null)).toEqual([])
    const [sessions, checks] = loadLines({ sessions: 1, max_sessions: null, checks: 2, max_checks: 2 })
    expect(sessions).toEqual({ label: 'sessions', tone: '', text: '1 running', detail: 'no max_sessions set' })
    expect(checks).toEqual({ label: 'checks', tone: 'warn', text: '2 of 2 running', detail: 'max_checks; one more waits in line' })
    expect(loadLines({ sessions: 3, max_sessions: 3, checks: 0, max_checks: 2 })[0].tone).toBe('warn')
  })
})
