// Questions and issue drafts a peer holds that this node does not mirror
// (#1299): read from each reachable peer's own list and shown beside this
// node's, each acted on where it is held, with the operator's word.

/** This node's own items, then each peer's that this node does not already
    show (a mirrored question is answered through this node), marked with
    the peer that holds it. */
export function withPeers<T extends { id: string }>(
  own: readonly T[],
  peers: ReadonlyMap<string, readonly T[]>,
): (T & { held_by?: string })[] {
  const seen = new Set(own.map((item) => item.id))
  const out: (T & { held_by?: string })[] = [...own]
  for (const [peer, items] of peers) {
    for (const item of items) {
      if (seen.has(item.id)) continue
      seen.add(item.id)
      out.push({ ...item, held_by: peer })
    }
  }
  return out
}

/** How often, in intervention polls, a peer's lists are read again: each
    read crosses the mesh, so less often than this node's own. */
export const PEER_POLL_EVERY = 6
