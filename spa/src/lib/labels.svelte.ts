// Readable labels for things the node names by a derived id: a memory's
// project by its remote (a project id is sha256 of the channel and the
// remote). Each channel's are read once per page load and kept.

import { SvelteMap } from 'svelte/reactivity'

import { api } from './api'

const projects = new SvelteMap<string, Map<string, string>>()
const askedChannels = new Set<string>()

/**
 * A project as a memory's scope reads: its canonical remote, or its name when
 * it has none, or null while the channel's projects load or when this node
 * does not list it.
 */
export function projectLabel(channel: string, projectId: string): string | null {
  if (!askedChannels.has(channel)) {
    askedChannels.add(channel)
    api
      .projects(channel)
      .then((r) => projects.set(channel, new Map(r.projects.map((p) => [p.id, p.remote_url || p.name]))))
      .catch(() => projects.set(channel, new Map()))
  }
  return projects.get(channel)?.get(projectId) ?? null
}
