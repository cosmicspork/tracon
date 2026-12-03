// The composer's bar: one segment per choice a start makes, in the order
// the choices depend on each other (channel, node, runs on, model, mode,
// repository, branch), then today's usage and the budget on the right. These
// are the rules for what each segment shows; Composer.svelte draws them.

import { modelLabel, phaseDefaults } from './bindings'
import { formatTokens } from './format'
import type { CeilingInfo, ChannelBindings, ModelOption } from './types'

export type SegmentKey =
  | 'channel'
  | 'runner'
  | 'runtime'
  | 'model'
  | 'mode'
  | 'repo'
  | 'branch'
  | 'reads'
  | 'when'
  | 'usage'
  | 'budget'

/** Each segment's label, shown above it on hover or focus and in its aria-label. */
export const SEGMENT_LABEL: Record<SegmentKey, string> = {
  channel: 'channel',
  runner: 'node',
  runtime: 'runs on',
  model: 'model',
  mode: 'mode',
  repo: 'repository',
  branch: 'branch',
  reads: 'also reads',
  when: 'when',
  usage: 'today',
  budget: 'budget',
}

/**
 * Whether "node" is worth a segment: not when this node is the only one
 * that can run, where it would only ever say this node's name. It shows when
 * there is a choice, or when the start goes somewhere other than here (this
 * node refused and a peer runs it, or nothing can run at all).
 */
export function runnerVisible(o: { eligible: number; selectedIsSelf: boolean | null }): boolean {
  if (o.selectedIsSelf === null) return true
  return o.eligible > 1 || !o.selectedIsSelf
}

/**
 * The model that will run for the phase this start begins: the one chosen,
 * or the channel's binding for that phase, or, with neither, whatever the
 * node defaults to (`null`, said as "automatic").
 */
export function resolvedModel(o: {
  chosen: string
  bindings: ChannelBindings | Record<string, unknown> | null | undefined
  phase: 'plan' | 'execute' | 'coordinator'
  models: ModelOption[]
}): { label: string | null; chosen: boolean } {
  if (o.chosen) return { label: modelLabel(o.chosen, o.models), chosen: true }
  return { label: modelLabel(phaseDefaults(o.bindings, o.phase).model, o.models), chosen: false }
}

/**
 * The one line under "automatic" that says what the channel binds: "personal
 * binds sonnet to plan, opus to build", or that it binds none.
 */
export function bindingLine(
  channel: string,
  bindings: ChannelBindings | Record<string, unknown> | null | undefined,
  models: ModelOption[],
): string {
  const plan = modelLabel(phaseDefaults(bindings, 'plan').model, models)
  const build = modelLabel(phaseDefaults(bindings, 'execute').model, models)
  const parts = [plan ? `${plan} to plan` : null, build ? `${build} to build` : null].filter(Boolean)
  return parts.length ? `${channel} binds ${parts.join(', ')}` : `${channel} binds no model; the node's default runs`
}

/** Today's usage against the channel's ceiling, `412k/4M`, or null when it has none. */
export function usageText(ceiling: CeilingInfo | null | undefined): string | null {
  if (!ceiling || ceiling.ceiling === null || ceiling.ceiling <= 0) return null
  return `${formatTokens(ceiling.usage_today)}/${formatTokens(ceiling.ceiling)}`
}

/** The budget as the segment says it: "no cap", or "2M". */
export function budgetText(budget: string): string {
  const n = Number(budget)
  return budget.trim() === '' || !Number.isFinite(n) || n <= 0 ? 'no cap' : formatTokens(n)
}

/** What the branch segment says: the branch typed, else what the agent will name, from where. */
export function branchText(branch: string, base: string, defaultBase: string | null): string {
  if (branch.trim()) return branch.trim()
  if (base.trim() && base.trim() !== defaultBase) return `new from ${base.trim()}`
  return 'new branch'
}

/** One segment as the bar draws it. */
export interface Segment {
  key: SegmentKey
  label: string
  icon: string
  value: string
  /** The operator changed it from what a start would use anyway. */
  changed: boolean
  /** The node refuses the start because of it. */
  bad?: boolean
  /** Nothing is chosen yet and a start needs it: drawn in the accent. */
  want?: boolean
  /** Read-only: no popover. */
  readonly?: boolean
}

/** `"model: opus (default)"`: the segment's label, value, and whether it is the default. */
export function segmentAria(s: Pick<Segment, 'label' | 'value' | 'changed' | 'readonly'>): string {
  return `${s.label}: ${s.value}${s.changed || s.readonly ? '' : ' (default)'}`
}

/**
 * Which fill each segment takes, left to right: the first is the accent, the
 * rest alternate two surface steps; open and refused ones take their own.
 */
export function segmentFill(o: { index: number; open: boolean; bad: boolean; lead: boolean }): string {
  if (o.open) return 'var(--seg-on)'
  if (o.bad) return 'var(--seg-bad)'
  if (o.lead) return 'var(--acc)'
  return o.index % 2 === 0 ? 'var(--s3)' : 'var(--s4)'
}

/** The next segment a ←/→ key moves to, wrapping at the ends. */
export function stepSegment(keys: SegmentKey[], current: SegmentKey, step: 1 | -1): SegmentKey {
  const i = keys.indexOf(current)
  if (i < 0) return keys[0]
  return keys[(i + step + keys.length) % keys.length]
}

/** The budget chips the popover offers, in tokens; empty is no cap. */
export const BUDGET_CHIPS: { label: string; value: string }[] = [
  { label: 'no cap', value: '' },
  { label: '500k', value: '500000' },
  { label: '1M', value: '1000000' },
  { label: '2M', value: '2000000' },
]

/** When a channel at its ceiling takes sessions again: the node counts the UTC day. */
export const CEILING_RESETS = '00:00 UTC'

/** What the "also reads" segment says: none, the one repository's name, or how many. */
export function readsText(list: string[]): string {
  if (list.length === 0) return 'nothing else'
  if (list.length === 1) return list[0].split('/').at(-1) ?? list[0]
  return `${list.length} repositories`
}

/** A forge identity typed into the composer, or why it is not one (`host/owner/name`). */
export function readIdentity(typed: string): string | { error: string } {
  const t = typed.trim().replace(/^https?:\/\//, '').replace(/\/+$/, '').replace(/\.git$/, '')
  const parts = t.split('/').filter(Boolean)
  if (parts.length < 3 || !parts[0].includes('.')) return { error: 'name it as host/owner/name, e.g. github.com/acme/lib' }
  return parts.join('/')
}
