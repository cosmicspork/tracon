// Labs (Settings › Everywhere › Labs): features that ship turned off, each
// behind a flag the operator turns on for every node. The node lists the
// flags (`node/src/labs.rs`); the interface asks `labs.on('id')`, which is
// false until the node's answer arrives, so a flagged screen never flashes in
// and out. See docs/reference/labs.md for how a feature enters and leaves.

import { call } from './api'

export interface LabsFlag {
  id: string
  title: string
  description: string
  /** The release that added it. */
  added_in: string
  on: boolean
}

export interface Labs {
  flags: LabsFlag[]
  /** `mesh`: signed by the operator key, the same on every node. `node`: kept by this node. */
  scope: 'mesh' | 'node'
  /** Whether this node can turn a flag on or off. */
  writable: boolean
  /** Why not, when it cannot. */
  refused: string | null
}

export const labsApi = {
  get: () => call<Labs>('GET', '/api/labs'),
  set: (id: string, on: boolean) => call<Labs>('PUT', `/api/labs/${encodeURIComponent(id)}`, { on }),
}

/** Whether `id` is on in `labs`: false for a flag it does not list. */
export function flagOn(labs: Labs | null, id: string): boolean {
  return labs?.flags.some((flag) => flag.id === id && flag.on) ?? false
}
