// The icons the interface draws (the session transcript, Home's composer and
// queue), by what they stand for: Nerd Fonts' Codicons (and one Octicon),
// drawn in --mono. The font subset keeps exactly these codepoints:
// scripts/subset-fonts.sh reads them from this file, so adding one here means
// running it again, or the new icon draws as a blank box. A plugin page draws
// one by name: `<span style="font-family: var(--mono)">{ICON.repo}</span>`.

/** A codepoint as its character; the source keeps the numbers readable. */
const cp = (n: number): string => String.fromCodePoint(n)

export const ICON = {
  read: cp(0xEA7B), // cod-file
  edit: cp(0xEA73), // cod-edit
  write_new_file: cp(0xEA7F), // cod-new_file
  execute: cp(0xEA85), // cod-terminal
  search: cp(0xEA6D), // cod-search
  fetch: cp(0xEB01), // cod-globe
  node_tool: cp(0xEB34), // cod-radio_tower
  mcp_or_plugin_tool: cp(0xEB2D), // cod-plug
  plan_update: cp(0xEAB3), // cod-checklist
  subagent: cp(0xEC20), // cod-robot
  thought_or_model: cp(0xEC10), // cod-sparkle
  report_message: cp(0xEA6B), // cod-comment
  operator: cp(0xEA67), // cod-person
  ask: cp(0xEB53), // cod-shield
  check: cp(0xEA79), // cod-beaker
  passed: cp(0xEBA4), // cod-pass
  failed: cp(0xEA87), // cod-error
  warning: cp(0xEA6C), // cod-warning
  pull_request: cp(0xEA64), // cod-git_pull_request
  merged: cp(0xEAFE), // cod-git_merge
  commit: cp(0xEAFC), // cod-git_commit
  branch: cp(0xEC6F), // cod-git_branch
  waiting: cp(0xF4E3), // oct-hourglass
  duration: cp(0xEA82), // cod-history
  fold_closed: cp(0xEAB6), // cod-chevron_right
  fold_open: cp(0xEAB4), // cod-chevron_down
  harness: cp(0xEB50), // cod-server
  cost_or_image: cp(0xEB29), // cod-package
  orientation: cp(0xEBD5), // cod-compass
  shown_work: cp(0xEA70), // cod-eye
  forge: cp(0xEA84), // cod-github
  closed: cp(0xEBA5), // cod-stop_circle
  check_mark: cp(0xEAB2), // cod-check
  cross: cp(0xEA76), // cod-close
  dot: cp(0xEA71), // cod-circle_filled
  ring_or_spinner: cp(0xEABC), // cod-circle
  submitted: cp(0xEC0F), // cod-send
  repo: cp(0xEA62), // cod-repo
  runner: cp(0xEA7A), // cod-vm
  budget_or_home: cp(0xEACD), // cod-dashboard
  usage: cp(0xEB03), // cod-graph
  upload_folder: cp(0xEA80), // cod-new_folder
  memory: cp(0xEA61), // cod-lightbulb
  more: cp(0xEA7C), // cod-ellipsis
  stale_page: cp(0xEA77), // cod-sync
} as const

export type IconName = keyof typeof ICON

/** The kind of call a transcript row stands for, as its icon says it. */
export type CallIcon = 'read' | 'edit' | 'write' | 'execute' | 'search' | 'fetch' | 'node' | 'mcp' | 'plan' | 'subagent' | 'other'

export const CALL_ICON: Record<CallIcon, string> = {
  read: ICON.read,
  edit: ICON.edit,
  write: ICON.write_new_file,
  execute: ICON.execute,
  search: ICON.search,
  fetch: ICON.fetch,
  node: ICON.node_tool,
  mcp: ICON.mcp_or_plugin_tool,
  plan: ICON.plan_update,
  subagent: ICON.subagent,
  other: ICON.mcp_or_plugin_tool,
}
