import { describe, expect, test } from 'bun:test'
import {
  bindingLine,
  readIdentity,
  readsText,
  branchText,
  budgetText,
  resolvedModel,
  runnerVisible,
  segmentAria,
  segmentFill,
  stepSegment,
  usageText,
} from './composerBar'

const models = [
  { value: 'anthropic/claude-opus', name: 'opus' },
  { value: 'anthropic/claude-sonnet', name: 'sonnet' },
]
const bindings = { phases: { plan: { model: 'anthropic/claude-sonnet' }, execute: { model: 'anthropic/claude-opus' } } }

test('runs on is hidden when this node is the only runner', () => {
  expect(runnerVisible({ eligible: 1, selectedIsSelf: true })).toBe(false)
})

test('runs on shows when there is a choice, or the start goes elsewhere', () => {
  expect(runnerVisible({ eligible: 2, selectedIsSelf: true })).toBe(true)
  // This node refused and a peer runs it: the one runner is not here.
  expect(runnerVisible({ eligible: 1, selectedIsSelf: false })).toBe(true)
  // Nothing can run: the segment says so.
  expect(runnerVisible({ eligible: 0, selectedIsSelf: null })).toBe(true)
})

test('the model shown is the one the phase this start begins will run', () => {
  // A session begins at execute; plan first begins at plan.
  expect(resolvedModel({ chosen: '', bindings, phase: 'execute', models })).toEqual({ label: 'opus', chosen: false })
  expect(resolvedModel({ chosen: '', bindings, phase: 'plan', models })).toEqual({ label: 'sonnet', chosen: false })
  // A choice wins over the binding, and is the changed state.
  expect(resolvedModel({ chosen: 'anthropic/claude-sonnet', bindings, phase: 'execute', models })).toEqual({
    label: 'sonnet',
    chosen: true,
  })
  // Unbound and unchosen: the node decides, said as automatic.
  expect(resolvedModel({ chosen: '', bindings: {}, phase: 'execute', models })).toEqual({ label: null, chosen: false })
})

test('the automatic row says what the channel binds', () => {
  expect(bindingLine('personal', bindings, models)).toBe('personal binds sonnet to plan, opus to build')
  expect(bindingLine('work', { phases: { execute: { model: 'anthropic/claude-opus' } } }, models)).toBe('work binds opus to build')
  expect(bindingLine('work', {}, models)).toBe("work binds no model; the node's default runs")
})

test('usage reads used/ceiling, and is absent without a ceiling', () => {
  expect(usageText({ usage_today: 412_000, ceiling: 4_000_000, state: 'under', unmetered_turns: 0 })).toBe('412k/4M')
  expect(usageText({ usage_today: 4_000_000, ceiling: 4_000_000, state: 'at', unmetered_turns: 0 })).toBe('4M/4M')
  expect(usageText({ usage_today: 12, ceiling: null, state: 'none', unmetered_turns: 0 })).toBeNull()
  expect(usageText(undefined)).toBeNull()
})

test('budget and branch say their defaults in words', () => {
  expect(budgetText('')).toBe('no cap')
  expect(budgetText('2000000')).toBe('2M')
  expect(budgetText('750000')).toBe('750k')
  expect(branchText('', '', 'main')).toBe('new branch')
  expect(branchText('', 'main', 'main')).toBe('new branch')
  expect(branchText('', 'release/0.66', 'main')).toBe('new from release/0.66')
  expect(branchText(' feat/x ', 'release/0.66', 'main')).toBe('feat/x')
})

test('a default value is marked in the label a screen reader hears', () => {
  expect(segmentAria({ label: 'model', value: 'opus', changed: false })).toBe('model: opus (default)')
  expect(segmentAria({ label: 'model', value: 'sonnet', changed: true })).toBe('model: sonnet')
  // Read-only usage is a fact, not a default.
  expect(segmentAria({ label: 'today', value: '412k/4M', changed: false, readonly: true })).toBe('today: 412k/4M')
})

test('fills: the first takes the accent, the rest alternate; open and refused take their own', () => {
  expect(segmentFill({ index: 0, open: false, bad: false, lead: true })).toBe('var(--acc)')
  expect(segmentFill({ index: 1, open: false, bad: false, lead: false })).toBe('var(--s4)')
  expect(segmentFill({ index: 2, open: false, bad: false, lead: false })).toBe('var(--s3)')
  expect(segmentFill({ index: 0, open: false, bad: true, lead: true })).toBe('var(--seg-bad)')
  expect(segmentFill({ index: 0, open: true, bad: true, lead: true })).toBe('var(--seg-on)')
})

test('arrows move between segments and wrap at the ends', () => {
  const keys = ['channel', 'model', 'mode', 'repo', 'branch', 'budget'] as const
  expect(stepSegment([...keys], 'model', 1)).toBe('mode')
  expect(stepSegment([...keys], 'channel', -1)).toBe('budget')
  expect(stepSegment([...keys], 'budget', 1)).toBe('channel')
  expect(stepSegment([...keys], 'runner', 1)).toBe('channel')
})

describe('also reads', () => {
  test('the segment says nothing else, a name, or how many', () => {
    expect(readsText([])).toBe('nothing else')
    expect(readsText(['github.com/acme/lib'])).toBe('lib')
    expect(readsText(['github.com/acme/lib', 'github.com/acme/proto'])).toBe('2 repositories')
  })
  test('a typed repository is a forge identity or says how to name one', () => {
    expect(readIdentity(' https://github.com/acme/lib.git/ ')).toBe('github.com/acme/lib')
    expect(readIdentity('gitlab.example.com/group/sub/lib')).toBe('gitlab.example.com/group/sub/lib')
    expect(readIdentity('acme/lib')).toEqual({ error: 'name it as host/owner/name, e.g. github.com/acme/lib' })
  })
})
