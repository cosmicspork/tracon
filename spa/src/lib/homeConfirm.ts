// Confirming an admin action on one node with a passkey enrolled at the
// mesh's home (#1298). The node's step-up refusal names home's address
// (`step_up.home`): the node's window opens it in a window of its own, home
// shows what the node says it is asking, the operator confirms there, and
// home's window hands the proof back to the node's (`postMessage`, to the
// node's origin only). The node's window sends the request once more with
// it, and the node takes it only for exactly that request.

/** What a node asks home to confirm, as home's address carries it. */
export interface HomeConfirmAsk {
  target: string
  op_hash: string
  /** The node whose window asked, where that is not `target`: an action on
      a peer, asked from another node's Settings. */
  via?: string
  action?: string
  summary?: string
  /** What is confirmed is itself a device approval (#1657): home confirms
      it with its own passkey, never through another window's approval. */
  own?: boolean
}

/** What home's window posts back to the node's. */
export const HOME_CONFIRM_KIND = 'tracon-home-confirm'

const HEX64 = /^[0-9a-f]{64}$/

/** The ask in home's address (`#home-confirm=1&target=…&op=…`), or null. */
export function homeConfirmFromHash(hash: string): HomeConfirmAsk | null {
  const q = new URLSearchParams(hash.replace(/^#/, ''))
  if (q.get('home-confirm') !== '1') return null
  const target = (q.get('target') ?? '').toLowerCase()
  const op = (q.get('op') ?? '').toLowerCase()
  if (!HEX64.test(target) || !HEX64.test(op)) return null
  const ask: HomeConfirmAsk = { target, op_hash: op }
  const via = (q.get('via') ?? '').toLowerCase()
  if (via) {
    if (!HEX64.test(via)) return null
    if (via !== target) ask.via = via
  }
  const action = q.get('action')
  const summary = q.get('summary')
  if (action) ask.action = action.slice(0, 200)
  if (summary) ask.summary = summary.slice(0, 700)
  if (q.get('own') === '1') ask.own = true
  return ask
}

/** The origin of home's address, or null when it is not one to trust. */
export function homeOrigin(home: string): string | null {
  try {
    const url = new URL(home)
    const local = url.hostname === 'localhost'
    if (url.protocol !== 'https:' && !(local && url.protocol === 'http:')) return null
    return url.origin
  } catch {
    return null
  }
}

/** The proof in a message home's window posted, when it is from home and
    for `opHash`; otherwise null. */
export function proofFromMessage(
  e: { origin: string; data: unknown },
  home: string,
  opHash: string,
): string | null {
  if (e.origin !== home) return null
  const d = e.data as { kind?: unknown; op_hash?: unknown; proof?: unknown } | null
  if (!d || typeof d !== 'object' || d.kind !== HOME_CONFIRM_KIND) return null
  if (d.op_hash !== opHash || typeof d.proof !== 'string') return null
  return d.proof.startsWith('home.') ? d.proof : null
}

const STASH = 'tracon-home-confirm'

/** Hold an ask through a sign-in at home. */
export function stashHomeConfirm(ask: HomeConfirmAsk | null): void {
  try {
    if (ask) sessionStorage.setItem(STASH, JSON.stringify(ask))
    else sessionStorage.removeItem(STASH)
  } catch {
    /* blocked storage */
  }
}

export function stashedHomeConfirm(): HomeConfirmAsk | null {
  try {
    const raw = sessionStorage.getItem(STASH)
    if (!raw) return null
    const a = JSON.parse(raw) as HomeConfirmAsk
    const viaOk = a.via === undefined || HEX64.test(a.via)
    return HEX64.test(a.target) && HEX64.test(a.op_hash) && viaOk ? a : null
  } catch {
    return null
  }
}
