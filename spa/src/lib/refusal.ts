// What to do about a node that will not run harnesses. The node names the
// check that failed, says what it saw and, since #1548, what fixes it for its
// runtime and error (`remedy` on its row). This table is only for a row from
// an older node that sends none.

const REMEDIES: Record<string, string> = {
  runtime:
    'start the container runtime, or set `podman` under [boundary] in node.toml, then restart the node',
  harness_unprivileged: 'run `tracon setup` to bring the base image and bundle back, then restart the node',
  no_runtime_socket: 'run `tracon setup` to bring the base image and bundle back, then restart the node',
  network_isolated: 'run `tracon setup` to bring the boundary in step, then restart the node',
  egress: 'run `tracon setup` to bring the boundary in step, then restart the node',
}

/** The remedy for a failed boundary check, or a way to find out: the node's own when it sent one. */
export function remedy(check: string | null | undefined, given?: string | null): string {
  if (given) return given
  if (!check) return 'run `tracon check-boundary --deep` at the node for detail'
  return REMEDIES[check] ?? 'run `tracon check-boundary --deep` at the node for detail'
}
