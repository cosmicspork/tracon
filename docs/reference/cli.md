# Commands

Every `tracon` command. `--help` on any of them says more.

| | |
|---|---|
| `tracon serve [--listen]` | run the node |
| `tracon setup [--no-runtime]`, `check-boundary [--deep]` | the boundary: the base image and harness bundle, and an older release's gateway removed. On a machine with no `node.toml`, `setup` first writes one declaring the machine's runtime (`[runtime.podman]`, `[runtime.apple]` in a Mac, `[runtime.kubernetes]` in a pod), or with `--no-runtime` one that declares none; `--no-runtime` on a file with no `[runtime]` adds an empty one. A node with no runtime has nothing to set up. A node with several runtimes sets each up in turn, and `check-boundary` names the runtime before each check and fails while any of them fails |
| `tracon service install\|uninstall\|status\|restart` | the platform supervisor (the desktop app runs these for you) |
| `tracon update [--check] [--json]` | move a standalone node onto the latest release: fetch this host's binary, verify it against `checksums.txt` and its build provenance (as `install.sh` does; needs `gh`), fetch the new release's harness bundle and sandbox base, replace this binary, and restart the service once no turn, check or review is running. Says the installed version and whether a restart is still pending. `--check` only says whether a newer release is out. A node the desktop app or a container deployment runs is pointed at that update path instead |
| `tracon auth issue [--public-url] [--yes]\|revoke [--yes]\|sessions` | off-machine access; `--public-url` prints the login QR; issue and revoke say which node they change and ask first |
| `tracon external show\|lane [--wait-budget]\|stop <channel>\|start <channel>` | a harness you run yourself, using this node's tools: how to attach it, the headers that label its calls (for Claude Code's `headersHelper`), and refusing or allowing external harnesses on a channel (`clear` is an alias of `start`) |
| `tracon remote show\|stop <channel>\|start <channel>` | agents off this host, through agentgateway (`[remote]`): each gateway's door per channel with an agentgateway route to paste and its key commands, the remote agents that called in the last day, and refusing or admitting remote agents on a channel without touching external harnesses |
| `tracon push ls\|rm <id>\|test` | the phones this node pushes to |
| `tracon mesh id\|init [--hub\|--home]\|invite\|members\|remove\|admit`, `enroll` | the mesh; `init --home` makes the first node the mesh's home, serving the hub itself |
| `tracon mesh move-home --to <url> [--yes]` | move a mesh from its standalone hub to this node, which is home: the operator key signs where it went, the old hub stops taking writes and tells members, and its members and frames are copied here. Run at the home node itself; `--node` is refused |
| `tracon channel create\|list\|bind\|share\|leave` | channels and their bindings |
| `tracon credential import\|ls\|rm\|share\|revokes` | what the broker holds (import is also on Settings); `revokes` lists which peers dropped a removed credential's copy and which are still owed a revoke |
| `tracon doc import\|ls\|get\|put [--format html]\|rm\|archive\|unarchive\|export\|reindex` | documents (import and export are Markdown; `put` writes either format, converting a document in place; `archive` and `unarchive` change only the flag), and rebuilding the vector index from them; import, preview, replace, download, archive, and delete HTML bundles in Documents |
| `tracon session start <prompt\|-> [--channel] [--repo] [--branch] [--base] [--model] [--harness] [--phase] [--budget] [--node] [--runs-on] [--json]` | start a session from a prompt with no work item, here or on a peer, as the Composer does; `-` reads the prompt from stdin, and with no `--repo` the repository is the current directory's Git remote (see [Starting work](../guides/sessions.md#starting-work)) |
| `tracon schedule add <prompt\|-> (--once <time> \| --every <unit> --at <time> [--on <day>]) [--tz] [--name] [--overlap] [--pause-after] [--keep-sandbox] [--node]` and the flags of `session start`; `schedule list\|show\|edit\|pause\|resume\|run\|rm <schedule>` | session starts kept to run later or on a repeat, on the node that runs them (see [Schedules](../guides/sessions.md#schedules)); a schedule is named by its id, a unique prefix of it, or its name |
| `tracon session show <package> [--jsonl]` | read a session package offline, with no node running |
| `tracon data export [-o]`, `data show <export> [--jsonl] [--kind] [--documents DIR]` | everything the node holds as one signed JSONL file, and reading one with no node running ([data contract v1](data-contract.md)) |
| `tracon session archive-legacy\|reopen --harness [--model]` | put sessions from a retired harness away read-only, and carry one forward onto a supported one, on its own model unless `--model` names another |
| `tracon session saved <id> [<index>] [--export <file>]` | what a session saved before each compaction and restart of its harness: the list, one save's full-text conversation, or one save whole as a JSON file (see [Before a compaction](../guides/sessions.md#before-a-compaction)) |
| `tracon session download <id> [-o <file>] [--force]` | a session's files as a zip, uncommitted changes included, whether or not it has ended; `<id>` may be an imported workspace's full id. Writes `workspace-<id>.zip` and prints the path; `-o -` writes to stdout, and a file already there is refused without `--force`. Not with `--node`: run it on that node |
| `tracon session continue <id>` | carry on a session a node restart cut off, or whose harness died and was not started again, on its workspace and harness (also the session's **Continue** button) |
| `tracon session fork <id> [--to] [--runs-on] [--branch] [--note] [--model] [--budget] [--task\|--new-task] [--send-transcript]` | fork a session: a new one from its branch and context, here or on another node of its channel, while it keeps running (also the session's **Move or fork** panel; see [More nodes](../guides/mesh.md#more-nodes)) |
| `tracon skill import <dir[#git-rev]>\|ls\|rm` | skill packages in a channel's launch manifest |
| `tracon memory ls\|add\|rm\|recall\|batch` | memories, and the promotion batch on demand |
| `tracon work add\|ls\|ready\|show\|edit\|close\|dep\|rm` | the ledger; `--project` and `--priority` take names (`[work]` names the priorities) |
| `tracon work export` | every item of every channel the node holds, closed ones included, one JSON object a line: `id`, `channel`, `title`, `body`, `state` (`open` or `closed`), `priority`, `project` (`id`, `name`, `repo_remote`, or null), `deps` (the ids it waits on), `holder` (the open session working on it, or null), `change` (`url` and `state` of what it published, or null), `created_ms`, `updated_ms` |
| `tracon work start <id> [--phase] [--node] [--runs-on] [--branch] [--base] [--model] [--harness] [--budget] [--repo] [--json]` | start a plan or execute session on an item, here or on a peer, as the Composer does (see [Starting work](../guides/sessions.md#starting-work)); `--runs-on` names the runtime it executes on, `podman`, `apple` or `kubernetes` (see [Where a session executes](../guides/sessions.md#where-a-session-executes)) |
| `tracon plugin add <owner/repo\|archive> [--channel]\|ls\|update [name]\|rollback <name>\|rm <name> [--purge]\|logs <name> --channel [-n]\|restart <name> --channel` | plugins: fetched and staged, then installed once you allow the install card; `logs` shows an instance's last lines and `restart` brings an unhealthy one back |
| `tracon repo ls\|show\|set\|rm\|build [repo]\|build --tools` | the `[[repo]]` entries (also **Settings → Channels → Repositories**), and building a repository's image from its default-branch Dockerfile; `build --tools` builds the node's tools image (`[sandbox] build`, see [Repository recipes](../guides/sessions.md#repository-recipes-on-the-stock-base)) and retries steps that failed |
| `tracon repo set <path> [--image\|--dockerfile\|--build ...] [--also-read <repo>]... [--needs-memory <size>] [--needs-cpu <n>]` | add or change an entry; every `[[repo]]` key has a flag (`tracon repo set --help`). A list flag replaces the list and one empty value clears it; `--needs-memory ""` and `--needs-cpu ""` clear those. A channel's entry is signed on a node with the operator key and forwarded from any other |
| `tracon repo volumes\|reset-volume <repo> <service>` | each repository's kept data for a catalogue service (`service_volumes`, also **Settings → Nodes → Service data**), and resetting one so its next session starts the service empty; refused while a session holds it |
| `tracon repo share <github.com/owner/name> --channel <c>` | give a repository's entry to a channel: signed by the operator key, it becomes the setup on every node that holds the channel and leaves `node.toml` (see the [mesh guide](../guides/mesh.md#repository-setups-a-channel-owns)) |
| `tracon policy keygen\|init\|sign\|push\|show` | the policy bundle |
| `tracon operator key status\|share --to\|drop\|rotate\|offer --to\|accept [--from]` | the operator key: which nodes hold it, giving it to another node, removing it, replacing it (every member moves its pin), and pinning it on a node that joined before any policy |
| `tracon name set\|rm\|show` | a record's name (a session, review, report, approval, manifest, transfer or check), shown by every node in the mesh; `show` says what an id, prefix or name refers to |
| `tracon metrics [--channel] [--days]`, `provenance <sha>` | what happened |
| `tracon gc [--apply] [--caches] [--builder] [--legacy] [--adopt-unlabelled] [--all]` | runtime storage and images whose owner is over, the image builder's cache and its size (reclaimed only with `--builder`, and only on Apple; Podman and Kubernetes list it with the command to clear it by hand), sandboxes a remote runtime keeps (`sandbox`: this node's sprites no open session runs in, at once where their session is over, else a day old), and when the `[gc]` schedule last ran |
| `tracon sandbox probe` | make one sandbox with a provider outside any session, connect to it, run a command, read its isolation back from the provider, and remove it |

Most commands talk to the running node over its API. The node is `TRACON_URL` when it
is set; else `http://` and `TRACON_LISTEN`, the address `serve` binds; else the address
the node serving this state directory recorded in `<state dir>/serve.json` (ignored, with
a warning, when the process it names is gone); else `http://127.0.0.1:7420`. Before
anything is changed, the node must be the one whose identity is in the state directory;
one that is not is refused, with its name. The check is skipped only for a node named by
`TRACON_URL` with `TRACON_STATE_DIR` left unset, which is how another node (through a
port-forward, say) is driven from a machine that runs its own; with `TRACON_STATE_DIR`
set and no identity in it, only an explicit `TRACON_URL` is written to. `TRACON_URL` and
`TRACON_TOKEN` point the commands at a remote node. The ones that act on this machine
itself ignore both: `setup`, `update`, `check-boundary` (which asks this machine's node only when
that node holds the Kubernetes sandbox port or, for Sprites dialling the node through the hub relay, the
relay stream; with no node running, the latter fails saying to start it), `service`, `enroll`, `mesh id`,
`credential import|ls|rm`, `policy keygen|init|sign|show`, and `session show` and
`data show`, which read a file and need no node at all. `--help` on any of them says more.

Most commands work on the node's own machine with no token, because the node takes a
loopback caller as the operator. The administrator routes never do: they take the
operator token even there, which the CLI reads from `TRACON_TOKEN` (`tracon auth issue`
makes a new one, signing every client out). Of the CLI's commands those are `tracon
operator key status|share|drop|rotate|offer|accept` and `tracon mesh move-home`. A
401 from one of them says so.

The JSON output of `session start --json`, `work start --json`, `session show
--jsonl` and `data show --jsonl` is stable: a field is only added, never removed,
renamed or retyped, except as a marked break (see [Stability](stability.md)). Other
output is for people and may change.

`--node <name or id>` runs a command that talks to the node on another node of the mesh
instead, through the node this CLI talks to: `tracon --node homelab plugin rollback
sql-review`, or `tracon --node homelab plugin ls`. A read runs as any member of the
mesh may; a change carries the operator's word, which the serving node gives at its own
machine when it holds the operator key (otherwise the refusal names the mesh's home,
where it is confirmed). A command that sends a query or uploads a file is refused with
`--node`, and so are the ones that act on this machine itself. `credential
ls|import|rm|share|revokes` with `--node` act on, and name in what they print, that peer,
never the local store; they need the node this CLI talks to running to relay through,
and `revokes --cancel` is refused, since it only forgets a revoke in a node's own store.
`session start`, `work
start` and `schedule add` read `--node` as the node the session runs on, placed from the
node this CLI talks to, as they always have.
