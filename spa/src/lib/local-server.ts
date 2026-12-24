// Settings' Local server form (node/src/local_server.rs): what the node found
// on its own machine or at a typed URL, and what may be saved of it.

import { formatTokens } from './format'

/** The key stored for a server that has none, which ignores it. A provider
    always names a credential; the node marks a sign-in holding this one
    `no_key`. The same string as the node's `local_server::NO_KEY`. */
export const NO_KEY = 'tracon-no-key'

export interface LocalServer {
  /** The base URL as it is saved: no `/v1`, which the gateway adds. */
  upstream: string
  /** A name no provider has taken. */
  name: string
  models: { id: string; context: number | null }[]
  /** Embedding models, which no session is offered. */
  embeddings: string[]
  needs_key: boolean
  error: string | null
  /** The provider already at this address, if there is one. */
  provider: string | null
}

export interface FoundServers {
  /** The node runs as a pod: its own machine is the pod, so it did not look. */
  pod: boolean
  servers: LocalServer[]
}

/** What the server lists, in one line: `3 models · 1 for embeddings`. */
export function countModels(server: LocalServer): string {
  const n = server.models.length
  const models = n === 0 ? 'no models' : n === 1 ? '1 model' : `${n} models`
  const e = server.embeddings.length
  return e ? `${models} · ${e} for embeddings` : models
}

/** A model's context as the form shows it. */
export function contextOf(model: { context: number | null }): string {
  return model.context ? `${formatTokens(model.context)} context` : 'context unknown'
}

/** Whether `upstream` is on the node's own machine, where a sandbox's own
    network access never reaches. */
export function onLoopback(upstream: string): boolean {
  try {
    const host = new URL(upstream).hostname
    return host === 'localhost' || host === '[::1]' || /^127(\.\d+){3}$/.test(host)
  } catch {
    return false
  }
}
