// Every condition of this node or this page, as one stacked strip above the
// page: one line each, icon | what + detail | action. Red is refusal and
// failure, the accent is something to do about this page or this node's
// configuration, grey is a quiet state that persists, green a confirmation.
// Amber is never used here: it means waiting on you.

import { ICON } from './icons'
import { remedy } from './refusal'
import type { RestartBannerView } from './restart'

export type LineTone = 'crit' | 'info' | 'dim' | 'ok'

export type LineAction =
  | { kind: 'link'; href: string; label: string }
  | { kind: 'reload' }
  | { kind: 'retry' }
  | { kind: 'restart' }

export interface StatusLine {
  key: string
  tone: LineTone
  icon: string
  what: string
  detail: string
  action?: LineAction
  /** Folded technical detail, as label/value pairs, opened by a click. */
  details?: [string, string][]
}

export interface StripInput {
  connectionLost: boolean
  node: { state: string; reconciling?: boolean; failed_check?: string | null; failed_detail?: string | null; remedy?: string | null } | null
  cannotRun: { detail: string; href: string; action: string } | null
  stale: { running: string; page: string } | null
  restart: RestartBannerView | null
  hubDown: boolean
  reconnected: number | null
  signIns?: { provider: string; nodes: string[]; href: string }[]
  policy?: { shipped: number; running: number } | null
}

const ORDER: Record<LineTone, number> = { crit: 0, info: 1, dim: 2, ok: 3 }

/** The lines to show, most severe first; within a tone, in the order the conditions are listed. */
export function statusLines(i: StripInput): StatusLine[] {
  const out: StatusLine[] = []
  if (i.connectionLost) {
    out.push({
      key: 'connection',
      tone: 'crit',
      icon: ICON.failed,
      what: 'Connection lost',
      detail: 'reconnecting. Saved work remains on the node; keep this page open to preserve unsent text.',
      action: { kind: 'retry' },
    })
  }
  if (i.node?.state === 'refused' && i.node.reconciling) {
    out.push({
      key: 'reconciling',
      tone: 'dim',
      icon: ICON.harness,
      what: 'Setting up the isolated runtime',
      detail: 'local tasks start once its checks pass.',
      action: { kind: 'link', href: '/settings#nodes', label: 'Details' },
    })
  } else if (i.node?.state === 'refused') {
    const check = i.node.failed_check ?? ''
    out.push({
      key: 'refused',
      tone: 'crit',
      icon: ICON.ask,
      what: 'Local tasks unavailable',
      detail: 'this node failed its isolation check.',
      action: { kind: 'link', href: '/settings#nodes', label: 'Review setup' },
      details: [
        ['check', check],
        ['saw', i.node.failed_detail ?? ''],
        ['remedy', remedy(check, i.node.remedy)],
      ],
    })
  }
  if (i.cannotRun) {
    out.push({
      key: 'cannot-run',
      tone: 'crit',
      icon: ICON.harness,
      what: 'This node cannot run tasks',
      detail: i.cannotRun.detail,
      action: { kind: 'link', href: i.cannotRun.href, label: i.cannotRun.action },
    })
  }
  if (i.stale) {
    out.push({
      key: 'stale',
      tone: 'info',
      icon: ICON.stale_page,
      what: `tracon ${i.stale.running} is running`,
      detail: `this page is still ${i.stale.page}.`,
      action: { kind: 'reload' },
    })
  }
  if (i.restart) {
    out.push({
      key: 'restart',
      tone: i.restart.tone === 'crit' ? 'crit' : 'info',
      icon: ICON.stale_page,
      what: i.restart.headline,
      detail: i.restart.detail,
      action: i.restart.offer || i.restart.withdraw ? { kind: 'restart' } : undefined,
    })
  }
  if (i.hubDown) {
    out.push({
      key: 'hub',
      tone: 'dim',
      icon: ICON.fetch,
      what: 'Hub unavailable',
      detail: 'local sessions continue. Queued shared updates are not yet confirmed on peers.',
    })
  } else if (i.reconnected !== null) {
    out.push({
      key: 'hub-back',
      tone: 'ok',
      icon: ICON.passed,
      what: 'Hub reconnected',
      detail: `${i.reconnected} queued update${i.reconnected === 1 ? '' : 's'} handed to the hub`,
    })
  }
  for (const s of i.signIns ?? []) {
    out.push({
      key: `sign-in:${s.provider}`,
      tone: 'dim',
      icon: ICON.operator,
      what: `${s.provider} needs a new sign-in`,
      detail: `on ${s.nodes.join(', ')}`,
      action: { kind: 'link', href: s.href, label: 'Sign in again' },
    })
  }
  if (i.policy) {
    out.push({
      key: 'policy',
      tone: 'dim',
      icon: ICON.ask,
      what: `This build ships working agreements v${i.policy.shipped}`,
      detail: `v${i.policy.running} is installed and still decides requests.`,
      action: { kind: 'link', href: '/settings#everywhere', label: 'Review and apply' },
    })
  }
  return out
    .map((line, index) => ({ line, index }))
    .sort((a, b) => ORDER[a.line.tone] - ORDER[b.line.tone] || a.index - b.index)
    .map(({ line }) => line)
}
