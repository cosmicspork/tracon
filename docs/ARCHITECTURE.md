# Architecture

The rules. This document holds the commitments, invariants, and boundaries that
constrain everything else, with rationale where the reasoning is not obvious. It
describes current constraints rather than implementation history. Planned work is
tracked as [GitHub issues](https://github.com/cosmicspork/tracon/issues).

`tracon`: named for terminal radar approach control. The facility sequences aircraft
and issues clearances; it never flies one. The node supervises and gates; it never
reasons.

## Problem

Agent work driven from TUIs on laptops produces four distinct problems: latency (a
TUI round-trips every keystroke; a chat interface round-trips once per prompt),
environment sprawl (agents running locally against remote environments force
devcontainers on the laptop just to run tests), no enforcement (working agreements
are prose the agent may not still have in context an hour in), and no visibility when
the laptops are closed. The system is a supervisor and control plane between the
human and existing coding agents. The node does not implement an agent loop; the
harness tracon is building, `tracon-agent`, is a separate binary that runs inside the
boundary like any other harness.

## Principles

- **The node supervises, it does not reason.** No model loop in the node. Harnesses
  are drop-in and replaceable; anything that tracks harness features will rot.
- **Enforcement over instruction.** A rule the node cannot enforce is a suggestion.
  Where enforcement is impossible, say so explicitly rather than implying uniformity.
- **Contain execution; ask about what leaves.** Inside the boundary an agent writes and
  runs commands unasked: the boundary holds no credential and reaches only what it was
  granted, so what happens there stays there. The node decides, or asks, where something crosses it —
  egress, a brokered credential, publication. This is the node's own answer to unattended
  work, so it does not depend on any harness's permission mode.
- **Local-first.** A hub outage degrades the system. It does not stop work.
- **Nothing in project repos.** No `.claude/`, no `AGENTS.md`, no tracon files of any
  kind, and no requirement made for tracon's sake: no endpoint or header in the
  application, no seeder, no tool added to its image. A repository supplies what it
  already has — its Dockerfile, its scripts, its tests — and the node supplies the rest.
  Config is materialized into scratch directories at session start.
- **The corpus outlives the tooling.** Memory, docs, work items, and events use
  boring schemas with plain-text export. When the orchestration layer becomes
  obsolete, the accumulated context must survive it.

## Direction

- A personal agent workspace: one node is a complete installation, and the mesh is
  optional. Independent installations, not multi-user tenancy.
- Enforce granted authority, not mandatory work items, phases, models or review.
- Keep untrusted execution isolated and credentials outside agent-owned state.
- Prefer useful environments, clear evidence and human intervention over more machinery.
- Record scoped decisions and supersede them explicitly; keep harnesses replaceable.
- Own the data: portable, independently readable exports; no node required to inspect
  them.
- Optimize useful work per interruption, not agent count.
- Keep the core accountable and personal workflows adaptable. Customizations reuse
  isolation, scoped authority, manifests and evidence; installing code grants no
  permission.
- The operator's scarce work is understanding the problem and judging the result;
  tracon's job is to take the implementation mechanics off their plate reliably.
  Follow-through after publication is opt-in for each channel and ends at the review
  gate: a failed check may bring the work back to its session, and what that session
  produces is reviewed like any other revision.
- Work may be started by something other than the operator's hand: a schedule kept on
  the node that will run it, or another session. Either starts an ordinary session,
  with the authority and the gates of one the operator starts. Triggers come from
  inside the mesh and from the operator's own API and CLI calls; the node takes no
  inbound webhooks.
- An agent that coordinates other agents is a session with tools for starting,
  reading, messaging and stopping sessions. It is not a loop in the node.
- One operator. Every node answers to a single operator identity, and what a node
  holds (credentials, repositories, documents) is decided by the channels it is given.
  The always-on node is the mesh's meeting point: with `[mesh] home = true` it serves
  the hub's routes itself (*The hub*, below), and *Mesh frames* describes what runs.
- Build on the existing ledger, documents, workspace snapshots, evidence, scoped grants
  and launch manifests. Do not replace the store, and keep any agent loop out of the
  node: `tracon-agent` is a separate harness binary run inside the boundary.

**How work is chosen.** Planned work is a GitHub issue, written ready to build: the
defect or change, its acceptance criteria, and no open design question. A design
question is settled before the issue is filed. An issue cites the real task, session
or run that showed it was needed; nothing is planned from a blog post, an idea or a
demo that was never missed on real work. Defects in the supported configuration come
first.

### The supported configuration

One configuration is what daily use runs on, and what a defect has to be in to come
first: the desktop app, on Linux with rootless Podman or on macOS with Apple
Containerization, Claude Code as the managed harness, a single node. Everything else
(the native harness, the Kubernetes runtime, the hub and mesh, the installed phone app,
moving work between nodes) is built, tested and in daily use. A session runs on one of the
node's own runtimes (Podman, Apple Containerization or Kubernetes) or on a mesh peer's,
or on Fly Sprites, the one remote runtime, billed to the operator's Fly organization. The distinction orders defects; it is not a warning about the rest. The
homelab node keeps running the hub and serving the phone.

## Topology

```
                        ┌──────────────────────┐
                        │  hub (cluster)       │
                        │  always-on, relays   │
                        │  ciphertext          │
                        └──────────┬───────────┘
                                   │
                       ┌───────────┴───────────┐
                 ┌─────▼──────────┐   ┌────────▼───────┐
                 │ eligible nodes │   │ PWA / desktop  │
                 │ any host that  │   │ clients        │
                 │ passes checks  │   │                │
                 └─────┬──────────┘   └────────────────┘
                       │ supervised exec
                 ┌─────▼──────────┐
                 │ isolated       │
                 │ harness runner │
                 └────────────────┘
```

Every admitted node dials out to the hub; nothing accepts inbound connections. Host
location does not determine admission: a machine is a node only when it can establish
and verify the harness boundary. The hub is also the relay — both must be always-on,
and the hub already treats work channels as ciphertext-only forwarding, which is what
a relay is. What is preserved from the earlier split design: the work channel stays
opaque to the hub, the policy signing key is never on it, and channel-scoped keys
mean the relay role can be split back out if the hub's host ever becomes the less
trusted option.

## The node

A single statically linked Rust binary that supervises harnesses, speaks the mesh
protocol, serves the embedded SPA, evaluates policy locally, brokers credentials and
tools, and persists everything to local SQLite. Explicitly not its responsibilities:
model inference, an agent loop, prompt construction beyond assembling injected
context, and any business domain.

Build rules: static musl on Linux `x86_64` (the node and `tracon-agent`), and Apple
Silicon macOS, SPA embedded so every node serves the identical bundle, log to stdout,
no self-daemonizing, clean SIGTERM, idempotent restart. Supervision is external — the platform's service
manager, which `tracon service install` or the desktop app sets up. The node
links no database driver: SQL is the `sql-review` plugin's, a separate static binary
built on Oracle's pure-Rust driver, so static musl never has to carry Oracle's glibc
client.

### Configuration

`node.toml` is the operator's file, and the node writes it through one path,
`config::edit`. Every writer (Settings, the provider and repository editors, mesh pairing
and enrolment, an approved egress ask or repository setup, the CLI) states its change as
typed operations: set a key, remove one, insert or remove an entry of an array of tables.
The edit applies them to the file as it stands with `toml_edit`, so comments, key order
and formatting survive and nothing the operator did not change is rewritten. Writing the
whole struct back instead turned every default into a pinned value and dropped every
comment.

Under one lock, an edit reads the file and checks the version the caller decided against
(the SHA-256 of its bytes; a mismatch is a conflict carrying the current hash), applies
the operations, and loads the result with every check a start makes. A result that would
not load is refused with the file untouched, so a write can never leave a node that will
not start. It then records a pending `config_audit` row (who, when, the hashes before
and after, each changed key with its values), renames the synced new file into place and
marks the row landed; a failed write withdraws its row, and a start settles a row an
interrupted edit left pending by the file's hash. The lock is a process mutex plus a
lock file beside `node.toml`, so the CLI and the serving node serialise too. The
`[[repo]]` table changes under one more lock, held from reading the live table to
setting it again, and its entries are matched by `path`, so a removed or moved entry
takes its own comments with it. The operator's devices get a push through the ordinary
operator notification path, keyed by the audit row. A writer whose operations depend on
what the file holds now decides again when another edit lands first.

`config_schema` describes every key: whether a change applies live or at restart,
whether writing it is an admin action (every key is), whether it names an executable the
node runs or a host path it reads or writes (and which rules of the path guard hold it),
whether its value is a secret the audit log redacts, and whether it is changed at the
node only (`host_only`). A test
walks the `Config` structs' own `Deserialize` and fails on a key without an entry, so a
new setting cannot arrive without saying which it is. The one other writer is the
load-time migration of a retired harness, which rewrites the file once and keeps the
original beside it.

**Live keys and the restart owed.** Every part of the node holds the `Arc<Config>` it was
given at start; inside it a `ConfigHandle` carries the newest file the node has taken in.
An edit through the node swaps it at once, and a file changed by another process (the
CLI, an editor) is taken in by the 15-second tick once two looks in a row see the same
version. That look takes the `[[repo]]` writers' lock, so it can wait behind an
`update_repos` that is itself waiting on `node.toml.lock` held by a CLI process; the tick
is delayed, not lost, and carries on once the CLI releases the lock. Code reads a live key through
`Config::live()`, which is the configuration the node started with with only the
schema's live keys laid over it from the newest file, so a reader that also touches a
restart key still sees what is running. Live today: `[[repo]]`, the `[session]` defaults
(budget, permission and approval timeouts, harness API timeout, default channel, claim
grace, suspend-after), `[publish]`, `[github] dispatch`, `[supervision]`, `[review]`
limits, `[notify] contact`, `[memory] promote_at`, provider prices,
`[sandbox] approved_images` and the `[docs]` export keys. Everything else (listeners,
the boundary and runtime, the mesh, providers' credentials and upstreams, the harness,
`[auth]`, `[ui]`) holds until a restart. The node remembers the file it started from and
reports the restart-only keys that differ from it now (`GET /api/restart`, and a
`restart` stream frame), which the interface shows as one banner on every screen. The
same status is Settings › Nodes › Restart on every node, changed file or not, with the
same single Restart control: a click reads the status again, restarts at once
(`when_idle`) when nothing runs and no session is live, and otherwise names what is
running and offers to wait for it or end it now. The frame follows running work too:
`restart::publish` compares `busy` and `closing` with what it last sent, and
`restart::watch` publishes again (at most once a second) whenever a session of this
node or one of its events changes, so a turn starting or ending updates the banner and
card within about two seconds; checks, review submissions and plugin instances, which
have no frame of their own, are caught by the 15-second tick.

**Restart over HTTP.** `POST /api/admin/restart {mode, expected_hash}` restarts the node
into the file the caller read; a file that changed since, or that would not load, is
refused, and the file is read again just before the restart, so one edited while the
restart waited is not restarted into. `when_idle`, the default, refuses new sessions and
turns and new `submit_review` calls, waits
(30 minutes unless the request says otherwise) for running turns, running required checks
and every review submission whose checks have not all run (they run one after another,
so a review between two checks is still in flight), then restarts; if they have not finished it gives up, takes work again and
pushes why. `now` answers with the live sessions it would end until the body confirms
them. What restarts the node is its supervisor: the fixed user service where it runs
under one (on macOS the node hands the unload and reload to a `tracon service restart`
in a process group of its own, since launchd stops the job's whole group when it unloads
it); where the deployment declares that the container is restarted on exit
(`TRACON_RESTART_BY_EXIT=1`, which the Kubernetes manifests set) the node drains, shuts
down as SIGTERM would and exits 0 for the kubelet to start it again on the same volume
and pod IP. Anywhere else the request is refused, because nothing would bring the node
back. A restart handed to the supervisor that has not happened two minutes later (the
node still running and not stopping) is given up the same way, so a failed restart never
leaves the node refusing work for good. The route is an `AdminAction`: free at the node,
and from anywhere else a passkey assertion bound to exactly this request, so the phone
can ask while a bearer token never suffices off the node.

**Last-known-good.** `serve` first takes an exclusive lock on its state directory and one
beside its `node.toml`; a second `serve` on either (a scratch node pointed at the real
config directory included) stops there, before it can count as anything. Each start then counts itself,
before the configuration loads, in `boot-attempts.json`, keyed by the file's hash; serving
for 30 seconds, or a clean stop, clears the count, so only a start that dies before it is
serving is a failure. A node that has run five minutes keeps the file it started from as
`node.toml.last-good`, beside it with its permissions, and every five minutes after keeps
the file as it is then when it loads, has held still since the last look, and differs from
what is running only in live keys, so last-good follows live edits rather than going
stale; a version is kept only once the running node has taken in its live keys. A start
that finds three failed starts in a row of one file restores last-good only when last-good
itself loads and the file is to blame: it does not load, or a restart-only key differs from
last-good's (both read as a start reads them, the retired harness migrated). The file is
read again under the edit lock first, and one edited meanwhile is left alone. It then keeps the failed file as `node.toml.failed-<ms>` (through a symlink,
under the edit lock), puts last-good in its place, and on the next successful start
records a `config_audit` row (actor `last-known-good restore`) and pushes it. A file equal
to last-good is never replaced, so the restore cannot loop. Undoing one is in
[RECOVERY.md](RECOVERY.md).

#### Editing from elsewhere

Every key is editable from wherever the operator is (`http::config_api`), except a few
the schema marks `host_only`. The state mount is changed in the file on the host and
never by an edit, since it decides where agents can write. The gateway's harness socket
path (`gateway.harness_listen`, whose directory the node creates) and the images and
bundles the node runs with its own sockets and credentials (`sandbox.base_image`,
`sandbox.bundle`, `sandbox.release_url`, a service's `bundle`) are outside the path
guard's rules, so they are
changed at the node, by hand or by an edit made there, and refused from elsewhere.

`GET /api/config` returns the file as written (`document`), as it loads with every
default filled in (`effective`), the redacted document as TOML text, the file's `hash`,
and the schema of every key. A secret's value is never sent, and neither is the value
of a key the node does not read (the schema holds an unknown key to the secret rule,
since a retired section can hold a credential); the text is rendered from the redacted
document rather than sent as written, because a comment can hold anything, a
commented-out key among it. An error that quotes the file is said without the quoted
lines. Reading needs only the cookie.

`PATCH /api/config {expected_hash, ops}` takes typed operations (set a key or an array
entry to a JSON value, remove a key or entry, insert an entry into an array of tables,
reorder one), at most 256, and maps them onto `config::edit`. `expected_hash` (or
`If-Match`, which the admin `op_hash` already binds) is required. Before anything is
confirmed the node answers only what it can from the request and its own state, in an
order that tells a caller nothing about a hidden value:

1. What the operations name, from the request alone: a string or a key holding a
   control, format or separator character (`\n`, `\t`, `\r`, a zero-width space, a
   direction override: Unicode Cc, Cf, Zl, Zp), which a prompt could not show as
   written; a key the node does not read; a secret's placeholder sent back as its
   value; a host-only key (`422`, key by key). The Settings save, the repository
   table and a new provider refuse such characters the same way.
2. A stale version: `409` with the hash now.
3. Operations that do not apply, a file that would not load (a builder table included),
   and keys a whole-table set or a new array entry would add that the node does not
   read (`422`).
4. A change that changes nothing writes nothing and confirms nothing, unless the request
   writes a secret's value: then it is confirmed like any change, so "nothing changed"
   never confirms a guess.

Then the request is an admin action: off the machine it is confirmed with a passkey
bound to its exact bytes, and the node words the prompt (`http::config_prompt`). It is
the one thing a phished confirmation would be judged by, so what could change what the
node runs, trusts, reads, sends or reaches comes first, in full: programs and host
paths, secrets (named, value not shown), host-only keys, keys the node does not read,
`auth`, `mesh`, `runtime`, `boundary`, `[harness]`, the gateway's allowlist
and socket, a provider's upstream, credential and sign-in, a repository's path,
preparation, lent credentials, egress, image, Dockerfile, context and checks, a
service's name and command, the checks run on submissions, the embedding
switch, endpoint, key and provider, the GitHub dispatch list, the preview origin and
listener, the gateway's forward port, external harnesses, the default and export
channels, the push contact, and how commits reach the forge. A value is never cut: a list shows the
elements it gains and loses, counted as a multiset so a second copy shows (`gateway.allow_hosts: + "evil.example"`),
a key the file did not write is compared with its default ("(from the default)"), a
value shows its old and new (`repo[0] ("/src/app").path: "/src/app" -> "/src/other"`),
an `http://` URL says "(cleartext)", and every string is quoted with `"`, `\` and any
character a prompt could not show written as an escape (`\n`, `\t`, `\u{200b}`), so
nothing in a key or value can pass for the prompt's punctuation or hide in it. A key
written under a built-in provider the file did not name until now says that it
creates the table and replaces the built-in provider. An edit
whose sensitive part does not fit 600 characters is refused, to be split. Routine keys
(`[memory]`, `[review]` limits, the session budget and timeouts, supervision's timeout
and dependency inputs, a provider's models and prices) follow, as many as fit, and how
many more; room for that count is kept, so it is never what is cut. An entry of an array of tables is named by its own `path`, `name` or `id` as
it was before the edit, with the fields that change ("repo "/src/app" added:
dockerfile = "Dockerfile", prepare = ["composer install"], prepare_credentials =
["NOVA"]"), and a key inside one by that entry; an entry under a key the node does not
read is named only by its index. A map entry's name is capped at 24 characters and
every part is cleaned of control, format and bidi characters. If a line ever has to be
cut on its way to a prompt (a device approval's included), it ends in an ellipsis.
Because the request names the version it was decided against, what the
prompt shows is exactly what the write changes. The path guard runs when the edit is
written, after the confirmation, so what it knows about the host's files (who owns a
path, whether it exists) is not answered to a cookie alone; its refusals come back as
`422` with each refused key and its reason. An edit that touches `[[repo]]` moves the
live table with the file, as the repository editor does.

**A peer's `node.toml`.** `GET` and `PATCH /api/nodes/{id}/config` are the same two
routes for another node, over the mesh (`ConfigRead`, `ConfigPatch`). The peer answers
a read from any member of `@mesh` its signed node list names, and runs an edit only
with the operator's word for it (an operator assertion, below). A read returns exactly
what the peer's own `GET /api/config` would. An edit is decided first on the asking node against the file as the peer shows
it: the version it names, the characters it holds (none a prompt could not show), keys
a peer may change, and the prompt, worked out from that file by the same code and
prefixed `On <peer name> (<first 8 of its id>…): ` within the same 600 characters (the
name is the peer's own word; the id is not). With the operator's word a peer changes
everything a remote edit with the node's own passkey may (#1299): who reaches the node
and where its credentials go included, since the word is the operator's, not the
peer's. Only the host-only keys (listeners, paths, the images and bundle the node
runs) stay with the node's own machine. Then it is confirmed: where the asking
node holds the operator key, there (a passkey off that node's machine), and that node
signs an operator assertion for exactly that edit on exactly that peer with the key;
where it does not, at the mesh's home, which signs it and hands it back to the asking
window (see [Mesh frames](#mesh-frames)). The peer checks the assertion, then runs the
edit as its own `PATCH` would, as an editor held to the same exceptions: the
version, the operations, the keys, the path guard against its own host, the audit row
(actor `peer <id> for <operator session>`), the push, and the live keys
applied at once. An edit is never queued: a peer that is away is refused at once, and
one that arrives after its two minutes is refused there. A peer's refusal is relayed
as the peer's, never as the asking node's own answer: `peer_refused`, the peer's message
cleaned and capped beneath the asking node's line, its kind and fields as data, a
conflict's hash only if it is one, and a status other than `404`, `409`, `412`, `422`
or `428` turned into `403` or `502`, so a peer cannot have the interface ask for a
passkey or a sign-in by answering `step_up_required` or `401`.

The routes that wrote `node.toml` (or what a harness runs) at the machine only are admin
actions now, confirmed the same way, each with a prompt the node words from its body.
The Settings save (`PUT /api/config`) and the repository table each require the `hash`
they were read with and write only over that version, so what is written is what was
confirmed; their prompts are made as above. Building a repository's image names the
repository; adding a provider is decided against the file and prompted as any edit
(the full upstream, the credential, the allowlist entry it adds), and its name and
credential must be short and plain; the launch manifest's instructions and agents
check their kind, name and channel before anything is confirmed, and the prompt shows
the text's size, the start of its SHA-256 and its first 200 characters, newlines as
escapes (any other character a prompt could not show is refused); starting, joining
or leaving a mesh names the hub, quoted. What stays at the machine (`auth::Loopback`) is
what acts on the host itself rather than on configuration: importing a skill package
(it reads a host directory the caller names), creating the policy signing key,
sharing and dropping it, the service lifecycle (install, uninstall), the storage sweep and
the boundary re-check. Restarting is not among them: it is `POST /api/admin/restart`
(above), which drains first and works under every supervisor. The desktop app's own
"Restart node" (General › Version & updates) runs `tracon service restart` through the
app and is shown only while the node does not answer or keeps exiting under its unit,
as the recovery path.

Two keys deserve a word, since a confirmed edit can set them. `[auth] trusted_proxies`
decides only whose `X-Forwarded-For` the node believes when it tells callers apart: set
to `0.0.0.0/0`, every peer is believed, so a caller chooses the address its per-address
login, ceremony and device-approval limits count against and the address an approval
page shows (the global limits still hold). It never makes a request local, since any
forwarding header makes it remote. `mesh.hub_url` points the node at a hub after a
restart. A hub sees routing metadata and ciphertext, can drop or delay what it relays
and serve stale policy, but cannot read a work channel's content, forge a peer's signed
command or serve a policy bundle it did not get signed. A hub of an attacker's choosing
therefore costs this node its mesh and shows the attacker which peers it talks to and
when. Both changes are in the audit log and the push.

#### The path guard

Remote configuration makes every key writable by whoever holds an admin session, and
agents write files: their workspaces, their scratch, the state volume a pod shares with
the node. A program key pointed at one of those files would run an agent's bytes as the
node; `embed.api_key_file` is read and sent to `embed.base_url` as a bearer token, so
pointed at the identity seed or an SSH key it would hand either to a host the writer
chose; a directory the node writes into or replaces could be one something else reads or
runs. `config::path_guard` holds each such key to rules for what it names
(`config_schema::PathKind`), and where a rule can be an allowlist, it is one:

- **Programs** (`runtime.podman.podman`, `publish.gh`, `publish.glab`, `publish.git`,
  `runtime.kubernetes.builder.buildctl`, `runtime.apple.container`): an absolute path
  without `..`, or a bare name looked up on the node's `PATH`, whose file name is exactly
  one the key runs (`podman` or `podman-remote`, `gh`, `glab`, `git`, `buildctl`,
  `container`), so a shell or interpreter installed somewhere trusted cannot stand in for
  it. Every symbolic link on the way is followed, by hand, and the directory each link
  lives in counts as much as the target. The target is a regular file with an execute
  bit, and neither it, the path as written, nor any link's directory is inside a place an
  agent can write. The file and every directory above it (and above each link) belong to
  root or the node's user, and none is writable by every user or by a group other than
  root's, macOS's `admin`, or the node's own, unless it is a sticky directory like
  `/tmp`. Outside a package manager's prefix (`/opt/homebrew`, `/usr/local`,
  `/home/linuxbrew/.linuxbrew`, `~/.local/bin`, `~/.cargo/bin`) none may be owned by the
  node's user, or writable by its group, either: an owner can always make a file
  writable, and this closes the chain where the node is made to write a file and then run
  it. A program whose path as written is inside a prefix is held to the prefix's rules
  even where a link there points outside it, as uv's tool links into `~/.local/share/uv`
  do. (The node's group counts as the node: on Kubernetes it is the volume's `fsGroup`,
  which makes the whole volume group-writable.) A bare name skips a `PATH` entry that
  fails these rules and runs the next one that passes, and every guarded program is given
  the node's `PATH` less every such entry, and less empty and relative ones, so a program
  that runs another (git its helpers, uv its tools) does not find a planted one. The
  node image (`Dockerfile.node`) installs `gh`, `glab` and `buildctl` as pinned,
  sha256-checked releases in `/usr/local/bin`, a trusted prefix owned by root, so the
  bare defaults resolve there; its `gh` is new enough (2.49 or later) for
  `gh attestation verify`. A node on a host runs whichever its service's `PATH` finds
  (Homebrew's, typically), at whatever version that is.
- **Secret files and directories** (`embed.api_key_file`,
  `runtime.kubernetes.builder.tls_dir`, `.docker_config`): only inside
  a directory set aside for the node's secrets, `<config dir>/secrets` (on macOS inside
  the directory that is both configuration and state, which counts as the node's own
  there) or `/etc/tracon` (where a pod mounts its Secrets); absolute; never inside a place an agent can write;
  never one of the node's own secrets under the state directory (`node.db` and its
  journal, `node-identity.seed`, `credentials.sealed`, `credentials.toml`, `policy-key`;
  matched by path, through links, and by file identity, so a hard link is caught); never
  under `/proc`, `/sys` or `/dev`; never in the operator's usual credential stores
  (`~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`, `~/.docker`, `~/.netrc`, `~/.claude`,
  `~/.config/gh`, ..., and a pod's service-account token); and owned and writable as a
  program's directories are, except that the node's user may write them. A secret
  directory may not hold the state directory.
- **The export directory** (`docs.export_dir`): only the node's own export area
  (`<data dir>/tracon/exports`), or an existing directory that holds a `.tracon-export`
  file and is outside every place an agent can write. The marker says the operator set
  the directory aside; it is not proof of that on its own, since an agent can write one
  into its own volume, which is why the place rule applies too. Never `/`, a system
  directory (`/etc`, `/usr`, `/var/lib`, `/System`, ...), the home directory itself,
  inside the configuration or state directory or a worktree root, a directory holding
  the configuration or state directory, or inside or holding a package manager's prefix.
  The export itself is written through the directory it checked: the directory is
  opened as itself (`O_NOFOLLOW`) and its descriptor compared by identity with what the
  check's own walk found, and from then on everything goes through that descriptor
  (`archive` opened from it the same way, documents read with `O_NOFOLLOW`, written to a
  new file with `O_EXCL | O_NOFOLLOW` and renamed with `renameat`, stale ones removed
  with `unlinkat` after an `lstat`). A link where a document goes is refused, and no
  link repointed after the check can move the export somewhere else.
- **Roots** (`session.worktree_root`, `external.repo_roots`): never `/`, a system
  directory, inside the configuration directory, a directory holding the configuration or
  state directory, or inside or holding a package manager's prefix.
- **The state mount** (`runtime.kubernetes.state_mount`): never `/` or a system
  directory, and never changed by an edit at all: it decides where agents can write, so
  it is changed in `node.toml` on the host. It holds the state and configuration
  directories by design, and everything under it counts as a place an agent can write,
  except the configuration directory's `secrets` (a sandbox is sent only the claim's
  top-level `tracon-*` volumes, over the files channel, never `config/`).

The node's own areas (the export area, the state and data directories for the bundle,
the configuration directory's `secrets`) are an exception to "never in a place an agent
can write" only where they themselves sit in one (macOS keeps them all in the state
directory; a pod keeps them on the claim), and the exception holds only for a path that
resolves into the area and passes through no link kept in any place an agent can write.
System and operator links on the way (`/var` to `/private/var` on macOS, `/home` to
`/var/home`) are fine; a link an agent made is not, so a path spelled in an agent's own
volume and linked into an own area is refused like any other path in the volume.

A place an agent can write is the state directory, the state volume, the session
worktree root, Podman's container storage (the data directory's `containers`, and
`/var/lib/containers` on Linux, where named volumes and container layers live), and the
node's runtime directory. In a pod the state volume is found from the running process
(the filesystem the state directory is on, or its nearest existing ancestor on a first
start, where `KUBERNETES_SERVICE_HOST` is set and the file declares
`[runtime.kubernetes]`; never `/` or a home directory), not only from `state_mount`, and an edit is judged against the places the
running node started with as well as those either file names, so two edits cannot move
the volume and then use what was on it. Every place is matched as written, as it resolves, and by the
identity of the directory on disk, so `/tmp` and `/private/tmp`, `/home` and
`/var/home`, or another letter case on a case-insensitive volume, are one place. The
home directory is `HOME` and, when it differs, the one the password database gives.

The rules apply at three points. An edit (`config::edit`) is refused when it makes any
guarded key break a rule it did not already break: what the old file broke is judged by
its own places, what the new one breaks by the places either file names, so moving the
worktree root away from a program in the same edit does not unmake it, and moving it
onto a program's directory is refused. A value that names nothing yet, somewhere only
root or the operator could put it, is allowed. A start (`serve`) does not refuse a file
that breaks a rule, because a node that cannot start cannot be reconfigured remotely
either; it warns about each key, and about each `PATH` entry the guard refuses. And at
use: every spawn of a guarded program (each of Podman's volume imports, exports and
copies) checks it again just before it runs and runs the path the check returned, so a
binary swapped or a directory loosened after the edit is refused there; the embedding
key file, the builder's token file and the registry's `config.json` are opened, then
checked, then compared by identity with what the check's own walk found, and read from
what was opened; the builder's certificate directory is checked with every `buildctl`
spawn, which reads it itself; the export directory is checked and opened as described
above before every export. At use a secret file outside the
dedicated directories is still read, so a key file placed by hand before the guard
existed keeps working (with the start's warning) until it is moved; every other rule
holds there.

What remains between a check and the `exec` or `open` after it is a window of
microseconds that only someone able to write the program's directories can use: root,
or, inside a package manager's prefix, the operator's own user. The guard does not
cover programs the node spawns by a fixed name other than `git` (`systemctl`, `id`),
which rely on the node's own `PATH`, which no key sets (the review capture's, the
session checkpoint's and the skill reader's `git` go through the guard);
configuration files a trusted program reads from the home the node gives it, which on
Kubernetes is on the state volume (the publish path's `git` is told to ignore them);
Podman storage moved elsewhere by `storage.conf`; and image keys (`sandbox.base_image`,
`[[repo]] image`), which choose what runs inside the boundary, not on the host, and
are held by digest pinning instead. The guard is a backstop behind the passkey every
admin save needs, the audit row and the push.

## Harness control

**The adapter trait is the interface**, and each harness reaches it over its own
protocol: Claude Code over the stream-json control protocol, `tracon-agent` over ACP.
They are functionally equivalent at the permission gate, which is the only place that
has to be true. The trait is the part of the system that rots:
version-pin harnesses per node, record the version on every session, check
compatibility at session start, and let an unknown harness id refuse to start rather
than fall back. A harness declares its own state layout and config files; nothing
outside the trait may spell a harness's name.

Which harness daily work runs on is a product decision (see The supported
configuration), not an architectural one: Claude Code today. The gate below is the same for both. That last rule is what made
each retirement cheap. tracon's first harness was omp, driven over the Agent Client
Protocol; removing it at the 2026-09-13 cutover to OpenCode took the adapter, its image,
its provider wiring and its catalogue workarounds, and nothing else. OpenCode, driven
over its server API, went the same way once `tracon-agent` covered the models it ran,
taking its gateway mount, its web interface, its terminal and the owner streams that
relayed them to other nodes. What survived both is the shared vocabulary the adapters
translate into (`node/src/adapter/types.rs` — tool calls, permission options, usage).
Sessions a retired harness ran are archived read-only rather than deleted, by the store
migration that came with its removal; see "A node that ran a retired harness" in
RECOVERY.md. A few concrete adapters behind one
trait is the whole ambition; a plugin system for harnesses is not.

The second is tracon's own: `tracon-agent` (`agent/`), for models that are not Claude
(local llama.cpp, the Codex subscription, any OpenAI-compatible provider). It is a
harness like the other, not part of the node: a separate binary in the boundary that
holds no credential, catalogue or settings, reaches models through the gateway, and asks
the node at the permission gate. Its wire protocol is `adapter/types.rs` itself, so its
adapter has nothing to translate: `adapter/native.rs` is the retired omp adapter's
handshake and pump over that shared vocabulary (the `acp` crate). Every node runs it,
since a model that is not Claude has no other harness. The node launches it with
`--sandbox-files`, so its file tools reach what the sandbox does (a delivered handoff
bundle, the scratchpad), as its shell already can; a standalone or host-launched run keeps
them under its working directory. See `agent/README.md`. It speaks Chat Completions to an
`openai`-shaped provider and the Responses API to the Codex backend (`openai-codex`). The
wire is the harness's concern: the gateway forwards either body untouched, adding only the
credential and, for Codex, the account id.

Its session outlives its process. The agent journals each session ahead of every step,
so when its process dies the supervisor starts it again on the same session scratch with
`session/load` (`HarnessAdapter::restorable`, `LaunchSpec::resume`): open permissions
expire, a turn it died in is settled as interrupted at what the gateway counted, and the
node sends one prompt of its own (`user_prompt` with `origin: node`) to carry the work
on. The agent answers each call it was running with "outcome unknown" and each it had not
started with "not run", so nothing runs twice unasked. Claude Code is restorable the same
way, by `--resume` of its own conversation record in its own harness state. A death
is a typed signal (`AdapterError::HarnessDied`): the turn it cut fails with it, the dead
handle refuses every later turn at once, and the supervisor dispatches nothing (no
decision brought back, no queued message) until the exit is in, or 10 s have passed
without it. The exit then says how it died (exit code, signal, an out-of-memory kill the
sandbox saw in its cgroup's `memory.events`, a pod's `OOMKilled`), and arrives as soon
as the process is gone: the protocol runner takes the sandbox's files back and removes
it behind the exit, and `kill` or a new spawn under the same name waits for that. The
relaunch prompt names the death, its cause, the last tool call and that background
commands are gone. Each restart is recorded as `harness_restarted`. A harness the OOM killer ended is not relaunched, and after two restarts in one piece of work, or three in a session, the next
death is not. Each of those ends the session as `harness_died`, with the cause in its
`last_error` and `error` event, and `tracon session continue` carries it on in a new
session. A node restart still ends the session (`node_restart`).

It keeps a long session inside the model's window itself, since no vendor does it for
it. Before a request that would come within 15 % (at least 16k tokens) of the window
the provider declares, or after the upstream refuses one as too long, the agent prunes
old tool outputs to a note of their size, then if that is not enough has the same model
summarise everything before the last stretch (`agent/src/compact.rs`). The summary
stands in for the transcript, followed by a record of the tool calls made and the
operator's own messages, both copied rather than summarised, so neither what ran nor
what was asked rests on the summariser's paraphrase: a local model asked to summarise a
task half done has been seen to write the other half as done. Both steps are journaled,
so a relaunch carries on the compacted conversation. The summariser's request goes
through the gateway and is counted and matched like any other; the node records the
compaction's start as `context_compacting` and its end as `context_compacted`, with the
summary, and never truncates a request.

It can also hand tasks to subagents (`spawn`): child conversations in the same process
that work with the same tools, run in parallel when spawned together, and return an
object in the shape the parent asked for. They reach the gateway with the session's key,
so the parent's budget pays and every request is matched as usual; each of their calls
is asked of the node like the parent's, recorded with the spawning call as its `parent`,
and the session log shows it nested under that call. A child may use another model
only from the parent's provider. A batch (`context` and named `tasks`) starts
sub-agents that work in the background and stay: their results reach the parent as
messages, `wait` blocks for them, `message` writes to one by name (or to `parent`, or a
sibling) and starts an idle or parked one again, and the operator can message or stop
one from the session page. Each run is told to wrap up at its request budget and
stopped at half as many again; how deep they nest, how many work at once, the budget
and when an idle one is parked are `[harness.subagent_limits]`. An idle sub-agent is
journaled, so a reloaded session has it back, parked.

Both harnesses report each sub-agent the same way, as a `subagent` session update: its
id (the call that started it), name, agent type, model, the parent call, its status
(`working`, `idle`, `parked`, `done`, `failed`, `stopped`), the tool it last called,
and its usage. The supervisor records it as a `subagent` event on every change of
status and at most every five seconds while it works, so the roster is drawn from
events and needs no table of its own, and the data export carries it. Claude Code's
sub-agents run only with `[harness] subagents` on (its `Agent` tool is otherwise left
out of `--tools`); the adapter reads `parent_tool_use_id` from the stream, so their
calls nest under the `Agent` call, their words stay out of the session's, and their
asks reach the node exactly as the parent's do. Nothing is allowed because the caller
is a child.

A session reads other repositories beside its own (`NewSession::also_read`, or its
`[[repo]]` entry's default). Each is seeded from the node's managed clone, exactly as a
workspace is, into a volume of its own (`reads-<n>-<session>`), and mounted read-only at
`/repos/<name>`. The copy has no `origin`, so nothing is fetched or pushed from it; the
gateway refuses Git traffic to any repository but the session's own, and the review,
checks, credentials and publication stay tied to that one. The create refuses a
repository the channel holds no forge credential for. The list and the commit each copy
was made at are kept in `session_also_read`, which a continuation or fork carries on.

One agent can also direct whole sessions on its channel with four node tools
(`mcp::sessions`): `session_start`, `session_status`, `session_message` and
`session_stop`. The node runs no loop of its own for this. The caller is a session or
a harness the operator runs, and each tool is a brokered call decided by the policy
like any other: the shipped bundle asks for starts and stops (a batch of starts is one
card) and allows reading and messaging. What the policy does not weigh is refused
before any card: a session an agent started starting more, a start past the caller's
`agents` limits (sessions running at once, and tokens spent between them while they
run), and a stop of a session the caller did not start. Who started what is kept in
`session_starter` on the node that was called, keyed `session:<id>` or `external` (every
harness on a channel is one caller, since a lane is only a label). A message reaches
its recipient as a prompt recorded with `origin: "agent"`, opened by text that names the
sender and says it grants nothing, beside a `session_message` event on both sessions.
The recipient's operator can mute a sender (`session_mute`), which refuses that sender's
next message before it is sent. Sessions on another node are reached through the
create, prompt and stop commands the mesh already forwards.

A coordinator (`Phase::Coordinator`) is a session whose work is that directing. It has
no repository and no branch: its workspace is an empty scratch volume, imported like
any other and never seeded from a clone, so nothing in it is a checkout, and its egress
grant opens no host, pattern or upstream. Its project is its channel's `coordinator`
project, with no remote. It is offered `Tools::COORDINATOR_TOOLS` (the node tools that
need no repository, and the tools of the channel's plugins and MCP servers). Its
sessions share a budget kept in `coordinator`, which counts a running session at its
budget and an ended one at what it spent. The node's background tick wakes it
(`SessionManager::wake_coordinators`): between its own turns, when a session it started
ended a turn with a new message, began waiting on the operator, ended, or was refused,
it is prompted once with what `session_status` says of them, and what it was told is
kept in `coordinator.seen`. Stopping it stops each live session it started first.

### Rules learned against real harnesses

Kept as rules:

- **Deny-by-default is correct.** A permission request the client cannot answer is
  denied, not silently approved. This is how local-first and fail-closed coexist:
  policy runs on the node, so auto-allowed work continues through a hub outage while
  anything needing a human blocks. Degraded means slower, never silently permissive.
- The node declares client-side filesystem reads unavailable, so the harness reads
  inside its runner rather than turning the node into a file server.
- Budget accounting charges the prompt tokens a call actually processed — fresh input
  and cache writes — and the output, not the cached context a long session rereads on
  every step; cache reads are recorded beside the charge.
### The launch manifest

**Customization is a node-owned object, not a directory the harness discovers.**
Skills, standing instructions, agents, the effective provider set and the policy
revision are built into one per-channel manifest with a content digest and a
revision number, and every session records the digest it launched under. The image a
session runs in is not part of it: that is the repository's, resolved at launch and
recorded on the session's start event with the repository image under it. A new
revision never changes a running session: the files were staged at launch, and
the next launch is what picks the change up. The node builds the manifest rather
than letting the harness resolve one because a harness's own resolution is not safe
to inherit: which of two same-named skills it loads, a skill fetched from a URL, a
symlink followed out of a package. So duplicates are refused at build, URL sources
are refused outright, and paths are validated and symlinks never followed. Skill
content is treated as code: a harness may register a `SKILL.md` body as a slash
command whose template is shell-interpolated, so an import records that plainly
rather than implying the package is inert data.

**`AGENTS.md` and `CLAUDE.md` are read, and that is accepted.** Claude Code loads
the repository's `CLAUDE.md` files, and `tracon-agent` puts the worktree's
`AGENTS.md` and `CLAUDE.md` in its system prompt and records that it did. Harnesses
read the repository, and the repository is allowed to contain instructions about
itself. The position that makes it safe is the one that has
always applied here — instruction content grants no permission. Every tool class
is `ask`, policy runs on the node, and a file in the worktree can ask for
something but cannot approve it. Nothing about the manifest, the orientation, or
the gate changes if a repository adds one.

**A settings file is not an instruction file.** Claude Code is launched with
`--setting-sources project` because that is what loads the repository's
`CLAUDE.md`, and the same source loads `.claude/settings.json`: permission rules
that allow a tool before the node hears the ask, and hooks and a status line that
run commands. So a workspace carrying one is refused at launch, and the shipped
policy refuses a write to any
`.claude/settings…` path or into `.git/` mid-session. Ignored files never reach a
workspace, so a checkout's own gitignored settings are unaffected.

**The ledger records a decision for every tool call, whichever harness asked.**
`tracon-agent` asks the node before each call; Claude Code lets reads and searches through
on its own rules and never sends a `can_use_tool` for them. The Claude adapter notices
a call whose result arrives without an ask and reports it, normalized exactly as an
ask would have been, and the supervisor records the `policy_allowed` the node's policy
gives it, marked `decided_by: harness`. The call has already run, so nothing is asked;
if the policy would have asked or denied, the record says the harness let it through
and what the policy would have done, rather than naming a rule that did not apply.

### Model auth

**Model credentials are brokered like every other credential.** The harness holds
only a placeholder session token and reaches every provider through the node's
gateway, which injects the real credential by header — no TLS interception, the
harness's own request forwarded with its own shape, which is what subscription OAuth
tokens require. An Anthropic subscription is lent to Claude Code sessions only: the
gateway refuses it to any other harness rather than dressing that harness up as
Claude Code, and a session's harness follows its model's credential
(`node/src/adapter/compat.rs`) so the refusal is the exception, not the path. **The credential is lent for inference and nothing else**: each
provider shape carries an explicit allowlist of the methods and paths inference
uses, matched on a normalised path, so the account behind the key — organization,
billing, API-key and file endpoints on the very same host — is refused before the
credential is attached, and the refusal is recorded on the session that tried. The
node's own probe token is narrower still: the models list and nothing else. When the node
embeds a channel's text through a provider it does so as that channel, on the channel's own
sign-in and against its daily ceiling, and no token can ask for that. The gateway is therefore the enforcement point for provider bindings
(fail closed) and the counting point for per-channel ceilings: usage is measured
where it happens, never reported by the harness. What a harness is wired to is the
same decision made early: only the providers that caller could actually spend on,
because a harness offers the whole model catalogue of every provider it is handed,
and a provider with no credential behind it fills the picker with models whose only
possible answer is a refusal.

**The node runs subscription sign-in itself.** Each subscription is minted by its
first-party client's OAuth app — Claude Code's for Anthropic, the Codex CLI's for
ChatGPT — and the node speaks those flows directly (`node/src/oauth/`): PKCE, a
loopback listener the node opens when the operator's browser is on its host, and
otherwise Anthropic's hosted code page for a paste or OpenAI's device code. Nothing
runs in a container and nothing is scraped from a terminal. The client ids and
endpoints were read out of Claude Code 2.1.247 and the Codex CLI and confirmed
against the live services; they are the providers' to change.

Anthropic tokens are the refreshable kind asking only for `user:inference`: an
eight-hour access token and a refresh token that rotates on every use and expires on
a fixed date about a month after sign-in, so the operator signs in again roughly
monthly. A refresh revokes the access token it replaces at once. ChatGPT access
tokens last ten days, and their refresh token rotates too.

A provider holds a sign-in per set of channels, so one channel can use a work
account and another a personal one. The first is held under the credential the
provider's entry names and each further one under `<credential>@<channel>`, marked
as that provider's (`Broker::family`). A sign-in takes over only the channels it is
made for: it replaces a sign-in serving nothing else, takes those channels from one
made here that serves more, and leaves a copy of another node's sign-in alone. Which
sign-in serves a session is decided per request by its channel
(`Broker::model_credential`): one made on this node ahead of a shared copy, then the
later sign-in. Each renews and is disconnected on its own. A node too old to know
this stores a shared `<credential>@<channel>` copy and never uses it.

One sign-in serves the mesh. Signing in shares the credential, by default, with every
member bound to one of its channels: it is a record on each of those channels
(`CredentialRecords`), sealed to the nodes that hold the channel and sent again beside
each snapshot, so a node that joins or was away learns it, and a node that does not
hold the channel never receives it. The credential carries the sign-in it came from
(a UUIDv7) and how many refreshes it has been through, and a holder only ever replaces
its copy with a newer one, so a delayed or replayed record cannot undo a refresh. Because a refresh revokes every other holder's tokens, each
version is renewed once: any holder may try, but only after the hub grants it the
claim on that version (`POST /v0/claims`, keyed by a hash of the sign-in so the hub
learns nothing about it). The winner tells the hub it renewed that version
(`POST /v0/claims/{key}/renewed`) and puts the renewed copy on the channels. The hub keeps
claims and renewals in its data directory for 30 days, so neither a restart nor a
holder away for days lets a stale copy win a claim: a claim on a renewed version is
answered `409` stale, naming the node that renewed it.

One holder renews first, half an hour before expiry: the one with `[mesh]
renew_credentials`, or else the only holder on Kubernetes (each node says which it is
on the sign-ins it publishes, and Settings › Everywhere offers to set one when none is); every
other holder tries a quarter of an hour before. Without a claim to be had — no hub, a hub
older than claims, one that cannot be reached — no holder renews and each says it is
waiting for the renewer, except the node set to renew, in the last five minutes before
expiry.

A holder whose copy is stale (the hub says so, or the provider refuses its refresh
token with `invalid_grant`) does not ask for a new sign-in at once. It asks the node
that renewed it, then after a minute every other holder, for the current copy (a
direct-sealed `CredentialRequest`, answered with a handoff by a holder whose copy is
newer and not itself known to be dead), and asks for a new sign-in only if none arrives
within two minutes. A node that wakes from a suspend asks every other holder of each
shared sign-in the same way before renewing anything. Every attempt is logged at INFO
with the credential, its version, the claim's result and the outcome, and the provider
card shows who last renewed a copy (the copy carries it) and the last renewal on the
node that failed.

## The gate

### Privilege boundary

The gate only works if the harness cannot reach what the node holds. **Every node
establishes this boundary or does not run harnesses.** There is no advisory mode: a
node that cannot enforce must not quietly run credential-adjacent work with a label
on it. Refusal is the honest state, verified at startup, and a refusing node still
serves its interface and relays so the refusal is visible from anywhere.

The boundary is capability-driven, not tied to an OS or product. Four
implementations exist — rootless Podman on a Linux host and Apple Containerization on a
Mac (each sandbox capability-dropped with no network at all, its one route the sandbox
protocol's socket to the node), Kubernetes (one sandbox pod per run, a NetworkPolicy
making the node pod's sandbox port its only route) and Fly Sprites (one Firecracker
microVM of Fly's per run, a Fly network policy of address rules making the node's
address, or the hub relay's, its only route). Over that one connection the node
serves the MCP and model gateway, the allowlist CONNECT proxy and the egress proxy as
tunnels on the sandbox's loopback. All answer the same checks behind the same seam.
A runtime is a driver (`driver::Driver`, listed in `driver::registry`): it makes,
reaches, reads back and removes sandboxes and proves its own boundary, while what the
node does the same way on every runtime (runners over the sandbox protocol, egress
grants, the trees it keeps in its files store) is written once over any driver
(`driver::Boundary`). Each runtime is one module under `driver/` and one line in the
registry; what only some runtimes have (committing a sandbox, a builder, volumes of
their own, a cluster's room and evictions) is an optional part of the trait with a
default, never a branch on the runtime's name. The interface holds no list of runtimes
either: each driver names itself (`provider::described::Described`, its title and a line
on what it is), the node's own row lists every runtime its build carries
(`known_runtimes`), and each runtime a node offers carries its title in the row the mesh
passes on, so a peer on a newer release that runs a runtime this build has never heard of
is still named as it names itself. A node may declare several runtimes, one per driver
(`boundary::Backends`, a backend each, sharing one set of egress grants): what is tied to
a session, snapshot or volume runs on the runtime it was made on (the session's
`runs_on`), what looks after every runtime (checks, setup, sweeps, the hello's runtimes)
goes through each, and a start walks them in the order `[placement] order` gives
(`session::placing`), the first verified, with room and meeting the session's requirements
taking it. The walk is a list of candidates tried in turn (`provider::place`), so a
further condition on a runtime is one more predicate on its candidate. The
harness reaches exactly two things: allowlisted provider hosts through the proxy, and
the node through the forward. A third tunnel carries the node's per-client egress proxy,
which opens nothing to a caller that presents no grant. The proxy never dials this machine or its link for a grant. In a cluster it sits
beside the API server and every service, so there it, and the allowlist proxy the node
serves there, also refuse private and carrier-grade NAT addresses,
`[runtime.kubernetes] internal_cidrs`, and cluster names (`.svc`, `.cluster.local`,
`.internal`, or no dot), before any lookup. Each looks a name up once, as absolute so no
search domain completes it, and dials only the addresses it checked, so a name that
answers differently a second time is never asked again.

Three things collapse the boundary and must be verified per environment:

1. **Runtime control in the harness.** A container-runtime socket or
   Docker-in-Docker gives the harness control of the gate.
2. **A shared privilege domain.** The harness must be unprivileged and isolated from
   the node; root in the node's own container fails the boundary even with no socket
   mounted.
3. **Direct egress.** Image build may use network; execution may not.

**Denied egress rejects; it does not drop.** A blackholed destination and a working
but slow one are the same thing to a caller, and a harness or a tool it runs may
fetch with no timeout of its own, so one dropped packet is a call that never
returns. A Podman or Apple sandbox has no route out at
all, so a denied connection fails at `connect(2)` and a denied name fails at
resolution, both in milliseconds; the allowlist proxy refuses an unlisted host with a
status rather than silence. `--deep` measures this rather than assuming it, and fails a
boundary whose denials take longer than a few seconds. On Kubernetes a NetworkPolicy
drops by nature and there is no portable way to make it reject, which is why a
sandbox's one route goes to the node and everything else it reaches is a tunnel there:
a sandbox that dials anything else is dropped, and `--deep` reports that as the
runtime's limitation rather than claiming the property.

**A harness container is a PID namespace with an init at its head.** A harness
need not reap what it and its tools start, and a stop that signals one process
leaves the rest. So the runner stops the container rather than the process: the init
takes the signal, the stop timeout bounds the wait, and tearing the namespace down is
what actually collects whatever was left running. A sandbox pod
gets the same number as its termination grace period; its first process is
`tracon-sandbox`, which supervises and reaps what it starts.

**A command run to completion in a pod reports what it did.** A check, a preparation or
a probe on Kubernetes is a sandbox pod of its own, its process run over the sandbox
protocol, so its exit code and its stdout and stderr come back over the connection as
on every provider. A pod that never connects (an image that cannot be pulled, an
eviction) is an error naming what its log said, never a made-up exit code. Only the
start is bounded by the provider (`[runtime.kubernetes] start_timeout_secs`, 15 minutes
by default, enough for a first pull of a large image), and a start that runs out says
what the pod was waiting for. The run itself has no runner limit: the caller's own
timeout stops it by removing the pod, and a caller that stops waiting removes it too.
The identity a check's evidence is keyed on is the image reference itself when it is
pinned by digest, because the kubelet runs nothing else under it, so an approval asked
of a runner that has run nothing still finds it. A tag is never an identity.

**A sandbox pod is sized and given what a browser needs.** Every pod names its own
CPU and memory requests and a memory limit (`[runtime.kubernetes.resources]`), because
a namespace's LimitRange fills in whatever a pod leaves out and refuses a request above
its default limit at admission. A session and a command run to completion are sized
apart: by default a session asks for 250m and 1Gi and a check or preparation for 500m
and 2Gi, both limited to 4Gi of memory and neither to CPU, which suits one shared
4 vCPU / 8 GB node where a Laravel suite with Vite and Playwright peaks around 2 to
3 GiB. A limit below its request is refused when `node.toml` loads. Each pod gets a
memory-backed `/dev/shm` (`shm_size`, 1Gi), since a container runtime's 64 MiB crashes
Chromium, and an emptyDir at `/tmp` that `TMPDIR` names, so an image whose own `/tmp`
the sandbox's uid cannot write still has scratch space. Neither emptyDir carries
anything the node did not put there, so the boundary's volume check holds.
`image_pull_secrets` names the Secrets a pod pulls with; left empty, the pod names
none and the namespace's default service account supplies its own, which is how a
registry integration that patches that account keeps working.

**A sandbox pod says what it is for.** Beside `tracon.dev/role=sandbox`,
`tracon.dev/node=<prefix>` and `tracon.dev/session=<pod name>`, which the
NetworkPolicies, affinity and the boundary checks select on, every pod carries
`tracon.dev/kind` (`session`, `check`, `prepare` or `probe`, set by each caller on
`RunnerCommand::labels`, since a runner is made fresh per call), `tracon.dev/sizing`
(`session`, `command` or `probe`: the `[runtime.kubernetes.resources.*]` table that
sized it, the knob a downsizing turns), and where they apply `tracon.dev/repo` (the
repository's short name), `tracon.dev/channel`, `tracon.dev/harness` (the adapter id,
on session pods and harness probes) and `tracon.dev/phase` (on session pods). A
cluster's metrics stack joins its per-pod CPU and memory to these through
`kube_pod_labels` rather than parsing pod-name prefixes, which are not a contract.
Values are sanitized to what a label allows (`runner::label_value`:
lowercased, other characters made `-`, at most 63) and left out when nothing is left.
Labels are readable by anyone with `get pods`, so none is ever a credential, a branch,
a prompt or a path; the owner of a repository is left out too. A session's labels live
on its `LaunchSpec`, so a relaunch keeps them.

**A pod the node cannot fit is refused, and says why.** Sandbox pods are placed beside
the node's own pod by affinity, through the scheduler: one that does not fit is failed
by the kubelet's admission (phase Failed, reason `OutOfcpu`, `OutOfmemory`, ..., no
container ever started), and a namespace's ResourceQuota or LimitRange refuses one at
create. The provider reports either as a refusal (`RunnerError::Refused`, classified
`out_of_cpu`, `out_of_memory`, `out_of_pods`, `out_of_ephemeral_storage`,
`out_of_other` or `quota`) naming the resource, what the pod requested and the
`[runtime.kubernetes.resources.*]` key that sizes it, rather than as a run that never
connected. A quota that covers a resource the pod leaves unset (`failed quota: ...:
must specify limits.cpu`, which every pod meets while `cpu_limit` is unset) is a
`quota` refusal that names the key to set. A pod the scheduler keeps `Unschedulable`
(its `PodScheduled` condition) past `[runtime.kubernetes] unschedulable_grace_secs`
(60 s) is an `unschedulable` refusal carrying the scheduler's message: a session's
start places the session again with the runtime counted full
(`placement::Room::Unschedulable`), and a check reports "could not be scheduled: ..."
as its result rather than waiting out its timeout.

**A sandbox pool can grow from zero.** With `[runtime.kubernetes.pool]`, sandbox pods
carry the pool's node selector (and the base's architecture, `kubernetes.io/arch`) and
tolerations in place of the affinity to the node pod, so sessions and checks run on
nodes of their own; nothing a sandbox reaches is tied to a machine (the bundle, the
supervisor's dial and the token are bound to pod addresses, the policies to labels). A
pool the cluster's autoscaler sizes from zero changes what "no place" means: a pod in
the pool gets `scale_up_grace_secs` (10 minutes) from when it was first
`Unschedulable`, since a new node takes minutes to boot and join and an autoscaler may
not say anything of the pod for over a minute. While it waits the provider reads its
events every few seconds: a `TriggeredScaleUp` is logged and keeps the long grace,
sticky from then on; a `NotTriggerScaleUp` (no node it could add would take the pod)
cuts it back to `unschedulable_grace_secs`. The refusal carries what the autoscaler
said, or that it reported no scale-up. Either way the refusal is `unschedulable`, so checks queue on it as
they do on a full machine. A session's start bound grows by the same allowance
(`Backend::start_allowance`). The `runtime` check refuses a pool of another
architecture than the pinned base, by its selector or its nodes' labels.

**Placement counts the cluster's room.** The Kubernetes candidate is full when a
session's pod and one check's pod (`resources.session` plus `resources.command`) do not
fit on the node pod's machine, or on the roomiest node of the pool (a pool with no node
has room to wait for, `Fit::awaits_node`): allocatable less the requests of the pods bound there
that have not ended (`driver::kubernetes::room`), read with cluster-wide read-only
`get`/`list` on `nodes` and `pods` and kept for 3 s. `[runtime.kubernetes] max_sessions` still
caps the count. A node that cannot read them places by count and records why
(`capacity.unread` in the placement event).

**A remote runtime: Fly Sprites.** `driver::sprites` makes each sandbox a sprite through
the Sprites REST API, with the API token read from the node's credential store for each
call. Nothing is mounted and nothing of the node's machine is used. Which way the
sandbox's connection goes is `[runtime.sprites] dial`.

Dialling in (the default), the node opens every connection. Where the node gives its
sprites this release's own bundle (no `[sandbox] bundle`, and `build_info::build()` says
this binary is the release its version names), a new sprite first fetches the release's
linux/amd64 archive itself (`sprites::bootstrap::FETCH`, as root, kept only if it matches
the digest the node read from the release's `.sha256`) while its network is still Fly's
default: nothing of the node's is in it, and nothing from the archive is unpacked or run.
Then its network policy is set to one rule denying every domain and read back as exactly
that (an empty list of rules is an open network, so none is ever set); it is checked for a
container runtime's socket; and a root script (`UNPACK`) checks the archive against the
node's digest again, relying on nothing the open phase did, and only then unpacks it to a
root-owned `/opt/tracon`. Otherwise (an unreleased build, `[sandbox] bundle`, a release
with no digest to read, a fetch that failed or an archive that did not match) the node's
own linux/amd64 bundle (`sprites::deliver`, packed once per process with its digest taken
as it is written) goes in through the API's file writes once the deny rule reads back, in
parts, as root, and a root script joins them, checks the digest and only then unpacks
them; the node logs why. Then the run's one-time token goes in and `tracon-sandbox` starts
as a sprite service listening on a socket in the sprite. The node connects through the API's WebSocket exec
(`sprites::opener`, an `Opener` for `SandboxServer::connect_with` and
`keep_connecting_with`): the exec runs `tracon-sandbox relay` to that socket, the
exec's stdin and stdout carry the sandbox protocol's TLS, and the token is in the
upgrade's header alone. A connection that ends without the command's exit has its exec
session killed, since Fly keeps it, and its slot, otherwise; the supervisor keeps
listening and the node's next connection, proving the run's resume secret, takes over.

Dialling out, the sprite fetches the release's linux/amd64 bundle itself (checked against
the digest the node read from the release's `.sha256`) while its network is still Fly's
default and nothing secret is in it. Then its network policy is set to address rules
allowing the node's address (or the hub relay's) and read back as written, it is checked
for a container runtime's socket, and only then is the run's one-time token written into
it and `tracon-sandbox` started as a sprite service (an exec would end after ten minutes)
that dials the node's sprite listener.

A domain rule that allows is never written: Fly's proxy ends TLS for one, which the pinned
connection refuses and which would show Fly the traffic. Under either policy a sprite has
no resolver, TLS anywhere else is cut, and plain HTTP reaches only Fly's egress proxy,
which refuses it. Auto-idle is off at create, so Fly never suspends a sprite under a
running session; a session put away is suspended (memory and disk kept) with the run held,
so the node opens nothing to it (an exec would start it), and brought back the node
connects in at once (dialling out, its supervisor redials on resume). The node owns,
there, only what it named `<prefix>-<node8>-…`, listed by that prefix; a sprite whose
session is over goes as the node sees the session end or as it starts, unless a reattach
record keeps it to carry the session on. It keeps no images, volumes or snapshots there,
so a repository's `prepare` runs in each session's sprite. The runtime check reads the
API and the bundle each sprite is given (or the way back and the release's bundle)
without making a sprite (each is billed); every sprite is held to the policy and the
socket check as it is made, and `--deep` makes one probe sprite and tries the way out
from inside it.

**The checks verify what runs.** They render the same run specification a session
uses onto a probe that is created but never started, so a mutating admission webhook
that adds privilege fails the check rather than passing the rendering, and a second
description of a session cannot drift from the first. `--deep` probes from inside:
no direct egress, denials that are refusals rather than silence, an allowlisted host
reachable, an unlisted host refused.

Contact-derived rules that stay rules: a bind mount over a symlink does not mask it,
so the harness state directory is built empty and only named files are mounted in —
nothing of the operator's leaks into a session, the same commitment as "nothing in
project repos" applied in the other direction. A sandbox never runs with
`label=disable`: the bundle is relabelled shared and read-only, and the socket directory
it dials is the node's, mounted read-only.

### Credential classes

Two classes, and conflating them is the most likely way to build a gate that is
theater.

| Class | Held by | Notes |
|---|---|---|
| Identity / mesh keys | Node, generated locally, never transmitted | Enrollment via short-lived code from an enrolled node |
| Action credentials | Node broker, sealed, harness has no read path | Forge tokens, deploy creds, database credentials |
| Model auth | Same store, kinds `api_key` / `oauth` | Injected by the gateway; the harness holds a placeholder |

If action credentials sit on the same UID as the harness, the agent has Bash and can
read them. That is not hypothetical — it is the exact shape the broker was built to
fix.

Broker invariants:

- **No accessor returns a secret a response could carry.** The ways out are
  environment for a node-spawned subprocess, header injection inside the gateway
  module, and a record sealed to a channel's nodes. Listings carry names, kinds,
  bindings, and env key names only.
- **A credential binds to channels and to nodes.** Empty `channels` means no channel
  — unbound is unusable, not universal. Empty `nodes` means the node holding the
  file; a list pins further, so a copied store brokers nothing elsewhere.
- **A record is kept only where it belongs, from whose it is.** A receiver keeps a
  credential's record only when it came on a channel the credential is bound to, it
  lists the receiver in `nodes`, and the sender may write it: the sign-in's origin,
  or a holder renewing the sign-in the receiver holds from that origin. Being named
  in the sender's own list is not enough on its own.
- **Widening a pin is explicit.** The CLI refuses to share a credential whose
  `nodes` does not already list the target. The authenticated interface may widen
  the pin — that is the operator deciding — and an empty pin gains the sharing node
  too, so sharing never locks the sharer out. Either refuses to share a copy whose
  origin is another node, and names it: the origin's revoke reaches only the
  nodes the origin lists, so a copy shared on from a holder would outlive it.
- **A credential's sign-in has one origin.** The node that mints its `grant_id`
  (a sign-in, a share of a credential that named none, or the first renewal of one
  from before sign-ins were named) is recorded as `grant_origin`, which every
  record carries, so a renewal put back by another holder is still the
  origin's. A credential imported here that names no origin is this node's,
  whatever `nodes` lists first; an origin the file names is kept. A copy from
  before origins were recorded reads its first node in `nodes` as its origin,
  the node that signed in or shared it, for `rm` as for `share`.
- **A node admitted learns what lists it from the channels.** Admission carries
  channel keys and the policy, and no credential: each credential bound to a
  channel the new node holds and listing it reaches it as that channel's record,
  beside the next snapshot. A credential that named no sign-in is given one first,
  minted and sealed where it is sent from; a copy of another node's sign-in that
  names none is left for its origin.
- **Importing over a shared credential keeps its holders.** When an import
  replaces a credential this node originated and shared, the nodes listed for
  the old one stay listed and the import is given a sign-in of its own, later
  than theirs, so a later `rm` revokes their copies. Those copies keep the old
  value until it is shared again; the import warns, naming them.
- **Removing a credential revokes it across the mesh, from its origin only.**
  `tracon credential rm` and `DELETE /api/credentials/{name}`, which the CLI calls
  when a node is running, leave a tombstone of the sign-in in the sealed store (the sign-in, its
  count of renewals, and its origin), and a handoff of that sign-in, such as a
  peer's refresh handed back, is refused and logged as a warning. Tombstones never
  expire; a copy of a later sign-in passes one, as does putting the credential here
  again. A tombstone of a copy that named no sign-in refuses every copy from its
  origin, since that origin's first renewal mints a sign-in that would sort after
  it; one left by the origin's own revoke of such a copy names no origin, since the
  origin holds nothing to renew, so its next share is taken. A re-share is the
  same sign-in, so a holder's own `rm` stands against the origin sharing it
  again, and only putting the credential on that holder (an import or a sign-in
  there) undoes it. Grants are UUIDv7s minted on different nodes, so clock skew between two nodes
  decides which of their sign-ins is the later; a re-share or reconnect within the
  skew of a removal can be refused, and putting the credential here again always
  works. When the remover is the origin, each other node in `nodes` is owed a
  direct-sealed revoke, recorded before the store loses the credential and
  delivered as policy rollouts are (queued at the hub, reconciled when the peer
  comes back, resent until answered). Otherwise the removal is the remover's
  copy alone, and nothing is sent. A peer obeys a revoke only from the origin of
  the copy it holds, and only when that copy is not of a later sign-in; it keeps
  any other, its own included, seals its store, and answers whether it dropped its
  copy, kept one, or held none. A revoke of a name it holds nothing under records
  nothing, unless it holds a tombstone of that sender's sign-in, so no member can
  plant one. A sign-in in progress on the peer is left to finish. `tracon
  credential revokes` (and `GET /api/credentials/revokes`) shows each peer as
  dropped, kept, not held, pending, or abandoned. Unlike policy rollouts nothing
  supersedes or prunes a revoke: a peer that has not answered after
  `REVOKE_MAX_ATTEMPTS` sends is abandoned. A send the hub could not be given,
  such as one to a node whose sealing key is gone, counts as one and is tried at
  every reconcile, so a node that left the mesh is abandoned after as many of
  those. A peer that goes quiet and comes back, or announces another
  application version or wire contract, perhaps a build that reads the revoke,
  is sent what was abandoned for it again from a fresh count; one that never
  comes back has to have its copy removed on that node. A receipt from a newer peer with an outcome this node does not know
  still confirms the revoke, shown as confirmed. `tracon credential revokes
  --cancel <id>` forgets one, for a peer that has left the mesh. A provider's
  `disconnect`, and removing a forge token in the interface, remove the credential
  here without a tombstone or a revoke.
- **Forge tokens reach git through the environment only** — an inline credential
  helper fed by variables — never argv, never `.git/config`, never a remote URL, so
  neither `ps` nor the worktree the harness receives ever holds one.

### Brokered tools

What the agent needs are not CLIs to wrap but verbs the node exposes over MCP: the
credential never leaves the node, the harness never sees a process, and channel
bindings apply because the tool is the node's. The node runs no SQL: database access
is the `sql-review` plugin's (`sql-review__query`, `sql-review__describe`), lent the
channel's `sql-read` or `sql-read-<profile>` credential per call. The database's
read-only account is the boundary. `sql-review` parses a statement only to classify it
as a read or a write, which is not a security control, so a misclassified write still
runs on the read-only account and fails there. Jira is the `jira-review` plugin's the
same way: the node has no Jira client, and the channel's `jira` credential is what the
plugin's manifest declares. Past approvals of the Jira tools the node had before the
plugin are presented as source (`schema::PRESENTATIONS`).

**Both MCP eras, one endpoint each.** `/mcp/{session_id}` and `/mcp/external/{channel}`
read the body as bytes and go through one `serve` in `http::mcp`, with the transport
rules in `mcp::protocol`. A request is modern when its `params._meta` names a revision
or its `MCP-Protocol-Version` header names 2026-07-28: it is checked against that
revision (headers against the body, required `_meta`) and dispatched by
`Tools::handle_modern` (`server/discover`, `tools/list`, `tools/call`; `subscriptions/listen`
is acknowledged and closed in `http::mcp`). Anything else is legacy and goes through
`Tools::handle` as before, answered in the revision `initialize` asked for (2025-11-25
back to 2024-11-05, an unknown one counter-offered with 2025-11-25). Both eras get
`202` with no body for a notification or a response the client sends, and `400` for a
version header the node does not serve. The tools offered and the policy deciding each
call are the same in both; only the envelope differs. The node's own client of
`[[mcp_server]]` servers and plugins stays legacy.

**A third door, for agents off the host.** `/mcp/remote/{channel}` is served on
`[remote] listen`, a listener of its own with no operator route
(`http::remote`). Its guard believes only an ES256 token one of `[[remote.gateway]]`
signed (`crate::remote`), never loopback, and puts the verified identity on the
request; `Caller::Remote` carries it, with the lane `remote:<gateway>/<sub>`
derived from it. It goes through the same `serve` and is logged like an external
call, under `caller = "remote"`. `Audience::Remote` is a positive list
(`Tools::REMOTE_TOOLS`) plus the tools of the channel's plugins and of each
`[[mcp_server]]` whose entry says `remote = true`; approvals are keyed
and read per remote lane. The node-local `remote_stopped` binding fences it apart
from `external_stopped`.

**Consequential verbs are scoped grants, not open tools.** Merge, publish, deploy, and
a plugin tool its manifest marks `consequential` (jira-review's `transition`) exist as
narrow tools rather than being absent, but each dispatch is decided twice: the signed
policy first — a trusted deny always wins — then a scoped [authority
grant](#authority-grants) naming that one target and, for merge, publish, and deploy,
the one revision it covers. A grant that does not exist, or whose target moved, is
asked, never assumed. A consequential plugin tool is never allowed by name: the bundle
naming it and the `[[plugin]]` entry's `allow` are both passed over, and only an
`authority::PLUGIN_CALL` grant decides it unattended. The node cannot read what a
plugin's arguments act on, so that grant's target is the one call,
`plugin:<plugin>__<tool>:<sha256 of the canonical arguments without operation_id>`
(`mcp::plugin_consequential`). As for the node's own verbs, the call needs an
`operation_id`, which the node adds to the listed schema, strips before the plugin sees
the arguments, and records the outcome under (`authority_action`), so a retry replays
it.

**Policy decides every tool call before the broker is touched.** An allow rule names
the tool exactly; a deny returns its reason to the agent; a tool the bundle does not
mention is put to the operator. Adding a tool never widens what runs unattended. A
missing, malformed, or badly signed bundle yields no rules, and no rules means every
request is asked: the failure mode of broken policy is more questions, never fewer.
Bundles are signed with a key never present on the hub, so a compromised hub can
serve stale policy but not new policy.

**Administration is an explicit operator capability, not a loopback exemption.**
Mesh admission, removal, and hub-key sharing, starting, joining and leaving a mesh,
and every `node.toml` edit accept authenticated administrators from the remote UI,
each confirmed there with a passkey (see [Reaching a node](#reaching-a-node)). So are
policy signing and installation, on any node that holds the operator key (below).
Creating the first signing identity, sharing, dropping, rotating or pinning the
operator key, and host
service actions require a local request (see [Reaching a node](#reaching-a-node)),
which a proxy on the node's own host does not make. Service actions name only the supported fixed supervisor,
refuse active work or ambiguous process identity, and report scheduling rather
than pretending a restart has already succeeded. The restart route that applies a
configuration change (see [Configuration](#configuration)) drains active work instead
of refusing it, and also restarts a node in a Kubernetes pod.

**The policy key is the operator key, and more than one node can hold it.** It stands
for the operator across the mesh: every node pins its public half (`policy-key.pub`,
handed over at enrollment) and accepts policy only from it. Any node holding the
private half (`policy-key`) signs and rolls out policy, for an administrator at the
node or from a browser signed in to it with a passkey confirming each request; a node
without it refuses to sign and says which nodes hold it. `tracon operator key share
--to <node>`, run at a holder after it shows the receiver's name and identity
fingerprint, seals the private half to that node's own key alone
(`Payload::OperatorKey`, direct). The receiver keeps it only if it is the key it
already pins, so a share can let a node sign but never change what it trusts, and
answers with a receipt either way. `tracon operator key drop` removes it from a node,
which keeps its pin. Each node's hello says whether it holds the key
(`policy.holds_key`), and policy status lists the holders. The key never appears in an
API response, a log line (the payload's field redacts itself) or a rollout row. The
expected shape is the always-on node holding it, with a recovery copy on a machine the
operator owns; see [RECOVERY.md](RECOVERY.md#the-operator-key).

**The operator key rotates, and a pin moves only along a rotation.** `tracon operator
key rotate`, at a holder, makes a new key and a record naming the old key, the new one
and when, signed by both (`policy-key.rotations` keeps every record the node has made
or taken). The installed bundle is signed again with the new key and travels with the
records (`Payload::OperatorKeyRotation`, direct) to every member whose hello still
names a key they moved past; a member that was away takes it when it comes back, from
the same reconcile that resends rollouts. A member moves its pin only if the records
form a chain from the key it pins, each signed by both of its keys, and the bundle
verifies under the last; anything else is refused whole. Rollouts in flight under the
old key are superseded, and a private half of a key rotated away is deleted wherever it
is, so the other holders hold nothing until the new key is shared with them. A node
that joined before any policy existed pins nothing; `tracon operator key offer --to
<node>`, at a holder, sends it the public half and the bundle
(`Payload::PolicyPinOffer`), which it only keeps, and its own operator pins it with
`tracon operator key accept` at that node after comparing the fingerprint, or
accepts its Home card with that node's own passkey (`AdminRequest::confirm_own`, which
takes neither Confirm at home nor a peer's assertion: both would be checked against
the key being offered). Rejecting an offer grants nothing, so a peer sends it with no
operator's word (`peer_routes::UNWORDED`). An offer never replaces a pin.

**A policy preview is a signed artifact with a fixed baseline.** Application
compares the preview's expected installed hash while holding the same policy lock
used for disk installation, cache replacement, and provenance recording. Refresh
cannot advance an old preview to a new baseline. Status reports verified installed
files separately from the actual running policy; a disk read cannot establish a
running hash. Initialization refuses any existing or partial signing installation.

**Sending a policy is not installing it.** Durable rollout targets become applied
only on an authenticated receipt matching sender, target, rollout, and exact
bundle hash, or on the peer's own signed hello naming that bundle and signing
identity. Offline, sent, and legacy targets remain unconfirmed; retry uses the
stored signed bytes. Optional application/wire/policy metadata is additive to
node advertisements without changing the wire contract. Missing metadata stays
unknown; neither a receipt nor an upgrade silently replaces a trust root.

**The signing node owns redelivery; the hub stays a relay.** A rollout is queued
for every target whose sealing key is known, reachable or not, and the hub's
retention holds it until the peer pulls. The signer reconciles each peer's newest
live rollout when the peer comes back, when the signer reconnects to the hub, and
every tenth heartbeat (which also picks up rollouts `tracon policy push` wrote to
the shared database): what was never queued is queued, and what was queued over
`RESEND_AFTER` ago without confirmation is queued again while the peer is
reachable, covering pruned and lost frames. A new rollout supersedes every
unconfirmed target of older ones, so an older bundle is never pushed again, and a
receiver refuses a redelivered bundle older than the one it has installed (or a
different one for the same version) and answers its own bundle, offered again, as
applied without writing anything.

**A plugin is installed on the operator's word, by digest, into a tree only the node
writes.** A plugin is a program (optionally with a static UI) released on GitHub in a
fixed shape: one archive per target, a `checksums.txt`, and a `tracon-plugin.toml`
manifest (contract 1) that is refused if it carries an unknown key. The node fetches
only from an owner in `[plugins] owners`, a key that is changed at the node alone. It
checks the archive against the release's checksum and unpacks only plain files and
directories, within bounds. It validates the manifest against the unpacked tree and
stages the build under `<state>/plugins/bin/<name>/<version>-<digest>/`. Then it raises
an install card naming the build by digest. The card shows the tools, the credentials
and when each is lent, the UI, the declared egress, and on an update the manifest diff
and the release notes. Allowing it is an admin action. The build becomes active only
then, after its tree digest is checked again, and the previous build is kept for a
rollback that needs no new card. Each format has one owning plugin, and a plugin's
name may not be an `[[mcp_server]]`'s. The plugin tree sits inside the state
directory, which an agent can write, so the path guard treats it as it treats the
export area: a node-owned exception. A program there is run only when it was reached
through no link an agent could have made and is writable by no one but the node, and
no directory key may point into the tree.

**A plugin runs as one supervised process per channel, holding nothing it was not
handed.** `plugin::supervisor` starts an instance when a channel's session first needs
it and stops it after the `[[plugin]]` entry's idle timeout, on an update, rollback or
removal, and at shutdown. Each start checks the active build's tree digest again and
its program through the path guard, then runs it with an empty environment except for
a per-start instance token, the node's public key and the contract version. Credentials
are lent per call, never put in the environment, so a plugin process left running
holds none. It speaks MCP over HTTP on a Unix socket in a private 0700 directory, with
no loopback-port fallback, since a port is reachable by every local user. It is ready
once `initialize` answers there. Failed starts back off from 1 s to 60 s and then leave
the instance unhealthy rather than retrying forever. The restart loop has the shape of
the sandbox's service supervisor but is not that code: that one spawns as another
user through the sandbox protocol and never gives up. A running instance holds off a
`when_idle` node restart, which it releases within its idle timeout once a drain
refuses the turns that would use it. A start is ready only once the plugin's
`tools/list` names exactly what its manifest declares: the manifest is what the operator
approved, so a build that serves more, or less, is refused for that digest rather than
offered.

**A plugin's tools are brokered as another server's are, with an attested caller.**
They are listed as `<plugin>__<tool>` to a channel that binds a credential the manifest
declares (any channel, for one that declares none) and that the `[[plugin]]` entry's
`channels`, when set, lists. That one rule (`plugin::offered`) also holds calls, pages,
previews and the dispatch of an approved card; format conversion, which is lent nothing,
is held to `channels` alone. Either way a plugin never runs on a channel the operator
left out. A call is decided by `upstream::decide` under an `Entry` for the plugin:
the signed policy by the namespaced name, a signed denial dominating, then the
`[[plugin]]` entry's deny, ask and allow, whose allow widens nothing without a trusted
bundle; a tool neither names is asked. The manifest's hint is shown and never read by
the decision, since it is the plugin's own word; its `consequential` mark is read, and
only ever makes a call harder to run. The policy matches a plugin call's arguments
without the prose its schema marks (`x-tracon-format`), as it matches the node's own
comment tools without theirs (`Tools::policy_arguments`), so a comment may name what a
denial names and is put to the operator instead. Every call carries `_meta.tracon`, a
caller context signed with the node's identity key (`plugin::context`): it binds the
call to its tool and canonical arguments, to the instance by the hash of its start
token, so a process left from an earlier start cannot answer for the new one, and to a
nonce and a 30-second expiry, so it cannot be replayed or carried to another call. The
same context lends, per call, the credentials the running build declares and the
channel binds; one marked `lend = "approved"` is withheld unless the call runs from a
card the operator allowed, and one with `select = "<argument>"` lends only the binding
that argument names, refusing the call before dispatch when the channel does not bind
it. The dispatch and the approval card's "Lent on allow" read one function
(`plugin::lending`), from the call as it would run, an operator's edit included. A call leases its instance, so the idle stop waits for it.
The context names its caller: kind `agent` for a session (with its id and harness) or
an external harness (harness `external`), and kind `operator` for a request from a
plugin's own page, sent to the plugin as `tracon/ui` (`Tools::ui_for_operator`). An
operator call is decided as a call to `<plugin>__ui` but never held: it runs unless a
signed rule or the `[[plugin]]` entry denies `ui`. Having no session, its `tool_call`
and `tool_decided` rows (for a change or a refusal; reads are not logged) go to the
channel's external log under `/plugins/<name>/ui` as the lane.

**Previews bind an approval to what the operator saw.** A plugin tool's card asks the
plugin for `tracon/preview` when it opens (`Tools::approval_preview`), as an asked call
would be made. The preview's opaque token, the version it was taken against, is kept
with the approval in the store, never sent to the page, which sees only its hash and
sends that back with the answer, so `decide_approval` lands only while the same
preview is kept. The approved dispatch signs the token into the caller context as
`preview_token`, and the plugin applies against it, refusing with `data.stale` if its
target has moved. The node settles that as failed, stale, not uncertain, since nothing
was sent. Staleness is enforced by the plugin at dispatch. The page's display is only
display. The preview as shown (`previewable`, `summary`, `body`, no token) is kept too,
as `preview_shown`, and stays once the approval is decided, so its page still shows what
was approved under "Preview you approved". The page is given it only when it is a preview
of the call as decided (the edit, if the answer carried one), so a later preview of an
edit nobody allowed never reads as the approved one.
An Allow that names the preview it read is also checked as it lands:
`Tools::answer_approval` asks `tracon/preview` again for the call that would run, and a
token other than the kept one refuses the answer (`SessionError::Stale`, a `409` whose
error has `kind: "stale"` and `stale: true`) before anything is decided, so the page
reloads with the fresh preview. A preview that cannot be taken then leaves it to the
dispatch check, which still catches a change landing between the two.

**An accepted Allow is not a run.** The answer returns once the decision is recorded;
the call runs after. The approval page follows it on the stream (the approval's
`approval_settled` event, read again from the approval as a fallback) for up to 15 s:
a call that ran shows "Ran" and the page leaves, one that failed or is uncertain keeps
the page with what happened. Past that, or once the operator has left, the shell
raises a toast for an allowed call that ends failed or uncertain, and `GET /api/queue`
lists the last day's as `failed`, which the home feed shows until this browser opens
each one. Prose in a format a plugin owns is rendered by that plugin's
`tracon/format/convert`, a pure function given no context and no credentials.

**Allow is held until a preview was shown.** Each preview also records, as
`preview_shown_for`, the arguments hash of the call it was shown for: set when the
plugin answered (`previewable: false` included), cleared when it refused, errored,
timed out or answered `-32601`. Unless the plugin's `[[plugin]]` entry says
`require_preview = false`, `Tools::answer_approval` refuses Allow when that hash is not
the call that would run (the operator's edit included), and `decide_approval` binds it
as it binds the preview token, so a preview that failed in another tab since is not
decided past. The check sits in the decide path, not the page, so an API, peer or
inline-card answer meets it and is told to open the card; the card itself is told why
(`allow_blocked`) and names the setting. Reject and Request changes never need a
preview, and calls that make no card (allowed outright, node tools, `[[mcp_server]]`
tools) never meet it.

**A plugin call's card is titled in words.** `Tools::approval_title` titles a held
plugin call with `mcp::plugin_title`: the plugin and tool, its `profile` or `key`
argument, and the first line of its `sql`, `summary` or `body`, bounded, never the
arguments as JSON, so bind `params` stay out of the title and the push. A shown
preview of the call as asked (not an operator's edit) retitles the waiting approval
with its `summary`'s first line (`mcp::preview_title`, `Store::set_approval_title`)
and republishes the queue. Either title starts with the plugin, tool and target as the
node read them from the call, so a summary adds words but cannot name another tool or
profile. The policy haystack is
`summarize`, unchanged, so a deny rule still matches `profile=<name>`.

**A plugin's UI runs in an opaque origin, and speaks to its plugin as the
operator.** `http::plugin_ui` serves each plugin whose manifest has `[ui]` on the node's
own origin, under `/plugin-ui/t/<token>/`, so its pages open wherever the interface does,
the phone included, and from another node's interface by going to that node. Every
answer there carries a CSP `sandbox` without `allow-same-origin`, so a page's origin is
opaque whatever frames it: it shares no origin with the interface or another plugin,
cannot read the node's cookie or storage, and `auth::guard` refuses `Origin: null` on
every other route, so it cannot reach the operator API. Nothing is served without a
capability token in the path, minted by `POST /api/plugins/{name}/ui` for one plugin and
channel (which starts the plugin for it), held in memory and forgotten after an hour
unused. The guard lets a page's own loads and requests through on the token alone, since
an opaque origin carries no cookie, and holds the page's opening navigation
(`Sec-Fetch-Mode: navigate`) to the operator's sign-in like any route. The node serves
the active build's `ui/` files itself, under a CSP whose fetch directives (`connect-src`, `script-src`, `style-src` and the
rest) are `'self'` plus the origin the request reached the node at (WebKit matches `'self'`
to nothing in a sandboxed document), with CORS for the opaque origin, and forwards `api/...` to the plugin's instance for the token's channel
(`Tools::ui_for_operator`): a request that changes something must come from an opaque
origin (`Origin: null`), as the page's do, only a few request headers pass (never a cookie, `Origin` or
`Referer`), and the caller context rides in a `tracon-context` header, kind `operator`,
tool `tracon/ui`, with `arguments_sha256` binding the method, the path as sent and the
body's hash. It is lent credentials by `plugin::lending`, as a tool call is, with each
`select` argument read from the query parameter of that name, and never as approved.
Policy decides it as `<plugin>__ui`: a signed denial or the entry's `deny`
refuses it, and otherwise it runs, never held, since the operator is the one asking.
Changes and refusals are logged to the channel's external log under the lane
`/plugins/<name>/ui`; reads are not, so a page that polls does not fill the log. The
interface frames the page with the same sandbox, `sandbox="allow-scripts allow-forms
allow-downloads allow-modals"`, never `allow-same-origin`, which on this origin would be
the interface's own; popups and top-level navigation stay off. The proxy is request and
answer, so a page has no WebSocket to its plugin.

**A plugin calls the node back as itself, on a socket that knows which instance it is.**
A plugin whose manifest names `node_methods` is started with `--node-socket`, a socket
`plugin::host` serves for that start alone; the supervisor binds it before the spawn and
drops it when the start ends. A request carries the instance's start token as a bearer
token, compared by its hash, and is answered only for a method the manifest names, which
the install card showed. Who is asking is the socket's, never the request's word. The
methods are `mcp::plugin_host`'s, reached through a weak reference the session manager
sets, since the tools own the supervisor. `approval/request` holds a `plugin_card`
approval whose arguments are the plugin's content in node formats (Markdown, unified
diff, word diff as before and after, key-value table, source); the page renders it and
allows no edit, and allowing it settles the card as approved without running anything,
for the plugin to act on. A card raised `on_behalf` of the agent call being served is
that session's once the node has verified the context is its own signature for this
instance and channel, so the session's wait covers it: the plugin can attribute only a
call it was actually sent. `approval/status` waits as an agent's status call does, on the
plugin's own cards only. `approval/withdraw` moves one of them still pending to the terminal
`withdrawn` state with the plugin's reason (`Store::withdraw_approval`, guarded on
`state='pending'`, so a decision or expiry that came first stands and is returned) and
settles it through the manager with the plugin as `withdrawn_by`, so the queue, the
session's wait and its audit read it as the plugin's, not the operator's. `tools/call` runs through the node's unheld path
(`Tools::call_for_operator`) with a `Caller::Plugin`, so the signed policy and the
callee's entry decide it, the channel's external log records it, and an ask is a refusal.

The contract as a plugin's author meets it (manifest, release, start, caller context,
previews and formats, the node socket and plugin pages) is [reference/plugins.md](reference/plugins.md).

### Authority grants

A grant is a local operator decision layered under signed policy, not a
replacement for it: `authority::decide` checks the signed bundle first (a trusted
deny dominates any grant, and an invalid or unsigned bundle still fails closed by
asking), then the store's live grants for that channel, action, and target — a
grant's own `deny` or `ask` outranks a broader policy `allow`, and no matching
grant asks. Every dispatch reads grants at that instant, so expiry and revocation
take effect immediately, never at the next poll. A grant is scoped to one target
(a pull request, a merge request, a deployment job, one consequential plugin call)
and, for merge, publish, and deploy, the one revision it covers; the target
moving to a later sha drops the grant rather than carrying it forward silently.
Grants are made and revoked one at a time in Settings → Everywhere › Signed policy.

### Review

**Review the diff with a session that never saw the implementation.** A model that
watched itself reason toward a design will rationalize it; a fresh session given
only requirements and diff will not. The agent has no forge token and never runs the
publishing CLI: submitting captures a **candidate** — an immutable copy of the
exact Git tree at the submitted `head_sha`, addressed by hash rather than the
mutable worktree, kept even after the review moves on — and each file's blob hash
is recorded at submit so approval of a branch that moved is refused naming the
files. Required checks run against an isolated copy of the candidate, never the
worktree, in a throwaway container with no credentials, no egress, and only the tools of
the image the operator validated for that repository. Which commands and which image is
the repository's `[[repo]]` entry in the node's own configuration — never a file in the
candidate, which could then choose its own gate, and a table a running node takes in
live rather than waiting for a restart, so an entry saved from Settings or the CLI
applies to the next session and check without ending the ones in progress — over the
stock base where the entry names no image. There is no node-wide list of checks: a
repository with no entry, or an entry naming none, runs none, and its review records
why; a command that image has no tool for is
recorded `not_runnable` — never a pass, never reusable evidence, and never a failure
the agent is asked to fix. The checks belong to the node, not to the tool call that
asked for them: `submit_review` starts them in a task of its own and waits only as long
as a status call may (45 s), because an MCP client abandons a call that runs long —
Claude Code 2.1.247 ended them at 5–5½ minutes whatever its MCP config said, and no
client waits past the twenty-minute `timeout` the node writes there — and dropping
the call must not drop the check, its `check_run` row, or the
session's way back out of `waiting_on_check`. Past that the call returns `checking` with
the id the review will have, `review_status` carries the wait and then reports the
review or the same refusal the call would have given, and a retry of the same candidate
against the same check definitions attaches to the run instead of starting another.
An external harness's `check_run` is held to the same wait: past it the call returns
`running` with a `run_id`, the run carries on detached, and `check_run_status` waits on
it or `check_run_cancel` withdraws it. Its runs are an in-memory table on the node
(`mcp::check_run::Runs`), scoped to the caller's channel: one nobody asks after for ten
minutes is withdrawn, a finished one's answer is kept thirty, and a restart forgets them.
Checks the machine had no room for (a pod the scheduler could not place, the kubelet
refused, or evicted under memory pressure; `review::checks::no_room`) are no verdict
and refuse nothing: the submission joins a line (`queued`, the session
`queued_for_check`), and while anything is in it the node runs checks one at a time,
the next only once none is running. Checks run only on the node's own runtimes: a
session's on the runtime it ran on, others on the first in the node's order that is
verified and meets their channel's and repository's requirements, each runtime with a line
and a `max_checks` of its own. Stopped
short of room three times, they are held
rather than tried for ever: the agent is told why, the session waits on the operator,
and submitting the same commit again puts them back in line. On Apple and Podman the
machine is not measured (`provider::room`): a Mac compresses and swaps rather than
putting a VM out, and the memory it reports available is a floor, not where a sandbox
fails. Sandboxes there are bounded by counts instead: `max_sessions` for sessions and
`max_checks` (default 2) for check and preparation runs, one more of which waits in
the line behind the limit and starts as soon as one ends, never counted as stopping
short of room. What a sandbox is made with comes from its repository: `[[repo]]
memory` is one run of its own suite, so a check is given that figure and a session
that plus `[sandbox] harness_memory` (`provider::memory::limit`). On Kubernetes the same figure is a check
pod's memory limit and, with the harness's, a session pod's, capped by the session pod's
own. A
restart interrupts whatever was still `running` and closes the sessions that asked for
it, like every other live session. Sandboxes run on the stock base on every runtime, so
an entry gives root `build` steps: the node layers them on the pinned
`tracon-sandbox-base` as the repository's one image, every harness runs in it from the
mounted bundle with no layer of the node's, and an `image` or a Dockerfile not
`FROM ${TRACON_SANDBOX_BASE}` is refused (`repo_image::refusal`). A Dockerfile
that is on the base is built (`crate::repo_image`) from the **default branch**, read
through Git's object store and never from a working tree, and the node records the
digest it built in its own state — the recipe is configuration, the digest is not,
because a locally built image has a different one on every node. That is also why a
recipe can be offered to another node (see Mesh frames) and its digest never is. Every
sandbox runs as the base's own user (65532), never root, with `/work`, `/cache` and its
home the base made that user's; the profile is part of the recipe's hash. A check run
builds first when the recipe has moved; an approval only reads, so it cannot start a
build, and a merged recipe change is a different execution image and therefore
different evidence. `build` steps are made into the image one of two ways, decided in
one place from what the driver declares (`driver::build_steps::way`): a builder that
builds them itself (`ImageBuilder::builds_steps`: Podman's `podman build`, a cluster's
BuildKit) is given a Containerfile written from them, one `RUN` each, and caches each
step as a layer; a runtime whose builder does not (Apple's, whose builder VM has a
network nothing here can hold to a list), or that has none, runs them in turn in a
sandbox from the base started as root (`Driver::as_root`), with no network but a
loopback tunnel to a listener serving an egress grant of exactly the entry's hosts, and
saves it with its snapshot (`Driver::snapshots`), configured as the base; every step
runs again whenever any changes. A driver with neither cannot build steps and says what
it lacks. `[sandbox] build` puts a layer of the node's own between the base and every
repository (`crate::tools_image`): its steps are built the same way, once for the node,
into a **tools image** keyed on the pinned base's digest, the steps and `[sandbox]
egress`, and recorded in the same table as repository builds under no repository (kind
`tools`). Every repository image is then built on it (its steps' `FROM`, a Dockerfile's
`${TRACON_SANDBOX_BASE}`), so its recipe hash moves with the tools image's digest, and
the row records the tools image it stood on (`repo_image.tools_image`); a repository with
no image of its own runs, prepares and is snapshotted in the tools image, so the
snapshot key's `image` is its digest. It is built on first need, under a lock of its
own, or by `tracon repo build --tools`; a failed step is recorded with the step and its
exit status and refuses every session and build that would stand on it until it is
asked for again, and a node that cannot build steps refuses them saying so, rather than
running on the bare base. With no steps there is no layer, and every key, name and
recipe is what it was without one. What every repository image and snapshot asks of the runtime's images (whether
one is there, what a tag names, removing one) is its `ImageStore`, apart from its
builder, so a runtime with a store, a root sandbox and a snapshot and no builder still
serves `build` and `prepare`; only a Dockerfile needs a builder. A Dockerfile, and steps
where the builder builds them, go through the runtime's `ImageBuilder`: Podman builds
into its local store; on Kubernetes the node runs `buildctl` against a BuildKit daemon
over mutual TLS, sends the materialised context itself, pushes to the configured
registry, and takes the digest from the build's metadata. The registry credential is
mounted only in the node's pod, but BuildKit's session auth hands it to the daemon on
request during a build, so it is scoped to the registry alone. `exists`, `identity` and
`remove` are answered by a runtime-neutral OCI distribution client
(`boundary::registry`); a registry that cannot be asked keeps the standing image in
use, a builder that cannot build is never held against the recipe, and a registry's
superseded image is kept one generation longer for pods still about to pull it. Each
harness is launched by its absolute path in the bundle, never by a `PATH` lookup. The
session's start event records the image it ran in, the repository image under it, and
the reason when it ran on the stock base instead. Dependencies arrive by **preparation**: the entry's `prepare`
commands run once per run, on a copy of the candidate, with a cache writable and an
egress grant for exactly the hosts the entry names, revoked again before any check
starts; every check then runs on its own copy of the prepared tree with the cache
read-only (uv, which cannot start on a read-only cache, is given a temporary one). That
cache is the run's own, copied from the repository's base cache and removed with the
run; from a prepared snapshot on a pod or an Apple VM, whose image carries the base
cache at `/cache`, it starts empty and is sent over that `/cache`, never onto storage
that would hide it, so preparation starts warm and only what it added comes back
(`Exclusions::Unchanged`, by change time) to be sent over the same image to each check. The base is written by one thing only — a preparation of the default branch, made
when the repository's image is built — so a candidate's install, which may run the
candidate's own scripts, can reach its own evidence and nobody else's.
That warm-up is also the only preparation lent a registry credential: the entry's
`prepare_credentials` name `env` credentials in the broker, each of which must name the
repository in its own `repos` (by path, or by a `group/**` prefix matched segment by
segment), and their environment goes into the warm-up's commands
and is taken out of what they print. With `[upstreams] preparation = "attach"` it goes
nowhere near the container: each credential has a declared host
(`config::upstreams`), the broker renders it as one sensitive header bound to that host
(`broker::upstream::Attachment`), and the warm-up's egress grant carries it. A plain
`http://<host>/…` request on that grant is the one thing the granted proxy sends on over
TLS of its own, to the declared host only, with the client's own credentials dropped and
no redirect followed; a CONNECT is never intercepted. The lent environment travels as secret environment
(`RunnerCommand::secret_env`), as every egress grant's proxy URL does, since that URL
carries the grant's password. Neither is ever written where another reader finds it.
Podman is given each name as `--env NAME` with the value in the `podman` process's own
environment, which only the node's user can read, rather than on an argv any local user
can list. An env-file was the alternative and would leave the values on disk if the node
died before removing it. On Kubernetes, where a pod spec is readable by anyone with
`get pods`, each run gets an immutable Secret, `<pod>-env`, labelled with its pod. It is
created before the pod (a pod naming a missing Secret never starts), referenced with
`secretKeyRef`, and given the pod as its owner so the cluster removes it if the node dies.
It is deleted once the pod has started, because the kubelet has read it by then and a
pod that never restarts never reads it again. A run that ends before it starts (a
failure, a kill, a dropped caller) deletes it on the way out, and the boundary check and
`reconcile` sweep any a dead node left. The Secrets rights are optional in the `runtime`
check. A node without them refuses a run carrying secret environment and never
downgrades it to a plaintext value. A session is such a run everywhere: its token at the
gateway and the MCP server and its egress grant
are secret environment, and Claude Code reads its MCP server, whose header carries the
token, from a staged file rather than its argv. A Kubernetes node without the rights
refuses every session up front, and issues no egress grant. A private package therefore reaches candidates and
sessions as cached bytes, never as a token, and a candidate that needs one the cache
does not hold fails its preparation rather than being lent the credential.
A preparation that fails runs no check: it is reported once, with the failing command,
its exit status and its output, each check it kept from running is recorded `not_run`
(never a pass, never reusable), and the refusal names preparation rather than a check.
Sessions get a cache of their own, one per repository and channel, that outlives each
session: it starts as a copy of the base, and what an agent fetches or compiles into it
(Cargo's output goes there through `CARGO_TARGET_DIR`) is there for the channel's next
session on the repository. No check mounts it, so nothing an agent wrote can make the
review gate pass; a check still prepares from the base. A session that needs
something running beside it (a browser to drive, a database to test against) asks for
it by name from the operator's `[[service]]` catalogue with `service_start`, which
waits, within a tool call's budget, for the entry's readiness probe; `service_status`
keeps waiting. It never names a bundle or a command. The sandbox's supervisor runs the
service from its bundle on every runtime (Podman and Apple mount the bundle, a
Kubernetes session's pod copies it in from the node), so it is reached on the session's loopback and reaches the gateway and nothing of
its own, and the policy bundle decides each service by its name: the shipped bundle
runs a headless browser unattended and asks about anything else. Loopback is only the
session's if the service binds nothing wider, so the release's browser bundle starts
Chrome on 127.0.0.1 directly, and the `browser` workflow smoke-tests each bundle,
upstream base bumps included. An entry that is only an image, which once ran as a
container beside the sandbox, is refused at load. Postgres and Redis are catalogue
services like any other, from bundles `scripts/database-bundle.sh` assembles (the
`databases` workflow smoke-tests both on both architectures). Each starts empty in a
session unless the session's repository keeps its data: a `[[repo]]` entry's
`service_volumes` gives each named service a volume of its own for that repository
(`<prefix>-svcdata-<hash>`, recorded in `service_volume`), a tree the node keeps and
sends into the sandbox at `/var/lib/tracon-services/<name>` on every runtime, the
service's `run` finding it through `TRACON_SERVICE_DATA`. It is taken back only when the
sandbox ends, after the sandbox's services have been stopped, so what comes back is a
cleanly stopped database rather than files copied mid-write; with two sessions on a
repository at once, the one that ends last is what the next finds. No tool a session has
resets one: the operator does (Settings › Nodes › Service data, `tracon repo
reset-volume`), refused while a session holds it, and a sweep removes it with the
repository's builds once no entry names the repository. It is counted in the data
inventory as Service data. The service's `service` events on
the session are how every path that removes the session's sandbox (its end, a kill, a
restart's reconciliation) finds and stops its services first. A session's pause stops
neither the sandbox nor its services today; both run until the session ends. What a repository asks of
preparation and does not get is said before launch: `GET /api/preparation` (shown under
the repository in the composer) reads the managed clone and names the install it would run,
the entry's `prepare` commands and the image, then every devcontainer field the node
will not honour (hooks, `initializeCommand` on the host, features, mounts, privileges,
environment, a `build`) and every install script a scripts-off install skips, each with
where that work belongs instead. Those that would stop preparation are told apart from
those it passes over, and none of them is ever run to find out: the preview reads files. A grant is one client's: the node serves its own
CONNECT proxy behind a second forward in the gateway, each preparation and session
presents the token it was issued as proxy credentials, and each is filtered
by its own host set — so nothing one may reach is reachable by another, none waits for
another, and a refusal is known to be that client's. Because that proxy dials from the
node's process, a granted name that resolves to the machine itself or to its link-local
range is refused whatever the grant says. A session, on either harness, holds a
grant for its whole life: the hosts every harness may reach, plus its repository's `egress` where the
entry sets `session_egress`. A refusal under it is an ask, not an end: the node raises
an approval (`request_egress`, one per session and host) and answers the CONNECT with a
reason naming it, since a connection cannot be held open while the operator decides; the
refusal is recorded on the session once per host, and the orientation says the same
before the first tool call. The operator's answer widens that session's live grant — for
ten minutes, for its life, or for its life and the repository's `[[repo]]` entry — and
runs nothing; a declined host is not asked again by a retried connection. The grant
replaces the harness proxy in the harness's environment, which the harness's shell
inherits; the model and the MCP server are on the gateway host, which `NO_PROXY` keeps
off any proxy. A check's evidence is keyed on source
revision, check definition, execution image, dependency inputs, and the preparation,
egress and environment it was given, and is reused rather than rerun only when every one of those is
unchanged — a resubmission that edits only the title,
description, or ticket prose reuses the same candidate's code evidence, and an explicit
rerun always makes a new record. Diff size is capped at submit, because complexity
accretes when nothing says no at submission time. An operator's hand-edit travels back
as a request for changes: the agent applies it and resubmits, and **the agent remains
the only writer to the worktree.** Every decision is recorded against the revision it
decided, with the requirements pinned as they were at submission — and bound to
it: approve, reject and request-changes all name the revision the operator
inspected, compared inside the statement that records the decision, locally and
for a verdict forwarded from another node. The commit cannot stand in for the
revision, because a resubmission may carry the same `head_sha` with different
requirements or prose; a verdict from a tab that read the revision it replaced
is refused and the review waits for a fresh reading. Unchanged code may reuse
its checks, never an unseen human decision.

Because every decision names its revision, a resubmission can show what answered
it. Beside the full diff against the base, the review carries the diff from the last
revision a verdict was given on to the one on the screen, and each piece of feedback
given on the way with the files the next revision changed. Both are read from Git in
the review's worktree between the two revisions' commits; when the worktree no longer
holds the earlier commit (a rewritten branch), the review says so rather than
approximating it, and a rebase between revisions shows what the base brought in too.

**An agent may draft a repository's entry; only the operator makes it one.** The
`repo_setup_*` tools read the default branch's commit, never a session's workspace, so
nothing a session wrote shapes the draft. A trial prepares that commit with a volume and
a cache of its own, reaching only the hosts the asking session can already reach, then
runs each check on a copy with the cache read-only and no network, the shape of a
required check. A host the draft names that the session cannot reach is reported as not
tried; asking for it with `request_egress` is how it becomes reachable, and hosts opened
that way are suggested in the next draft. A proposal is an approval whatever the policy
says, checked before the card is raised. The node writes it, as the operator left it, in
place of the repository's entry. It never changes whether that entry opens its egress to
sessions. Trials are held in memory: a restart drops a report, not a decision.

**The node vouches for the revision and the checks; what an agent shows is its own
account.** The candidate's tree, the required checks run against it and every decision
bound to it are records the node made. What an agent shows helps the operator judge a
change, not settle it, and stays with the review rather than going to the forge. A
document an earlier release attached as a demonstration still shows, linked by its hash
and flagged stale once it changes; nothing attaches new ones.

`show_work` is how an agent gives that account itself: evidence that the change works,
captured running. It needs `paths` (a page, screenshot, recording or output file); the
Markdown is an optional caption of at most 1,000 characters, and a diff or a copy of the
changed files is refused. Prose for the operator goes in `submit_review`'s `note`, stored
as the review's summary at the submitted commit, never as shown work and never sent to
the forge. Its files are read from the
workspace snapshot the node exports, never a host path the agent names: a path that
leaves the root, names `.git` or passes through a symbolic link is refused. They are
stored as an immutable HTML bundle (`shown-<id>`, a slug `doc_write` and `doc_delete`
refuse), so a page is served only from the preview origin under its content security
policy; plain files get a listing the node writes, and the caption is rendered
with its images named rather than fetched. The `shown_work` row records the commit the
workspace was at; a review reads it against its latest revision and marks it stale once
they differ, beside the required checks the node ran on that commit. It is node-local
like those checks, attaches to the review the agent names or else to every review of its
session, and is dispatched before the policy is consulted, like the operator
interventions: it reaches the operator and nothing else.

A row with `proposal` set is a proposal rather than an account: layouts or flows put to
the operator to choose from. It is stored, attached and rendered the same way and
labelled as a proposal wherever it is read (the review and session pages, the session
log, a reviewer's orientation). A plan session is offered `show_work` and everything it shows is a
proposal; it cannot pass `proposal: false`.

**Narrative reports are not publication candidates.** `submit_report` creates an
owner/channel/session-bound report without Git or a repository. Acknowledgement
and requests for changes compare the inspected content hash atomically; mirrors
cannot change ownership, channel, session, or review kind. An acknowledged report
continues to replicate, while code publication and review-session creation reject
report IDs. Notification delivery records only push-service acceptance, never
human receipt; `report_status` exposes the separate operator decision.

**An issue draft reports back to whoever drafted it.** `report_issue` stores a
draft the operator publishes to GitHub or discards; publication records the
issue number beside its URL, and a discard records the operator's reason.
`issue_report_status` reads that outcome under the same ownership rule as
`review_status`: the drafting session, or the channel's external callers when
there was none, on the node that drafted it. Like `approval_status`, it is
dispatched before the policy is consulted, so a signed bundle that predates it
cannot turn reading one's own draft into a question for the operator. The
draft is measured as the exact body GitHub receives (one builder,
`published_issue_body`, serves both), in characters, against 60,000, a margin
under GitHub's observed 65,536. Publishing goes through `issue_create`'s own
code (`issues::publish_report`) with the channel's GitHub credential, so one
path writes an issue; a request sent with no answer heard leaves the draft
uncertain, to reconcile by its marker, never retried blind. Its maker may
revise a draft by passing its `issue_id` back to `report_issue`: the text is
replaced in place, id and marker kept, until the operator publishes or
discards it, after which a revision is refused naming which.

**Nothing a session calls waits on a person past one status call.** A person
answers in minutes or hours and an MCP client abandons a call long before that, so
every tool that waits on the operator returns within 45 s with `still_waiting` and
a handle, and a status tool carries the wait: `ask_operator` returns a
`question_id` that `question_status` reads, `request_egress` and every gated call
an `approval_id` that `approval_status` reads, and `submit_review` a `review_id`
that `review_status` reads. The state lives in the store, not in the call, so a dropped or timed-out
call loses nothing and an answer given in between is read by the next status call.

**The node owns the wait, not the agent.** Nothing makes an agent call a status tool
again: it can end its turn on `still_waiting`, and a session whose turn ended used to
be finished with — a plan session closed `phase_done` on its plan, and the question
it was waiting on became unanswerable with it. So at the end of every turn, and on a
5-second tick between turns, the supervisor reads what the session waits on
(`session::waits`): its unanswered questions, its undecided reviews and narrative
reports (checks still running included), and the gated calls it asked the operator
to allow. A session with one open is not ended and its phase is not marked done: it
is held as `waiting_on_you`, harness and container kept, and the idle suspension of
published sessions passes it by. Each decision — answered, cancelled, approved,
changes requested, rejected, published, checks failed, run, expired — goes back to
it as its next prompt carrying what the status tool would return, together with
what is still open. Whatever a status call already returned decided counts as told
and is not sent twice. Once nothing is open and nothing untold remains, the turn's
end does what it always did; a closed work item still ends the session at once. A
decision the API makes nudges the supervisor; the tick is the backstop for one
nothing announced. Egress asks are not held on: a refused connection raises one
whether or not the agent wants the host. Nor are issue drafts, which say outright
that they do not pause the work.

A node that stops (or a restart that finds one) puts a held, idle session away as
`suspended` with what it was waiting on in its `state` event, rather than closing it
`node_restart`; its questions stay answerable. Once everything it waited on is
decided, the node carries it on as a new session on its workspace whose handoff
note carries each decision.

**A waiting session's sandbox is paused before it is released**
(`session::put_away`). Where the runtime offers `Driver::put_away` (`PutAway`, which
says what it keeps: everything, freeing CPU, or CPU and memory for a runtime that can
hibernate), the idle and unattended suspensions pause the sandbox instead of
releasing it, unless `[sandbox] paused_secs` is 0. The supervisor saves the
session's context first, taking its trees back as a release would; then the runner
writes the sandbox's reattach record with the pause time, holds the sandbox
protocol connection (`SandboxConn::hold`: a frozen supervisor cannot answer the
node's pings, and a held run does not expire while its connection is down), and the
driver pauses it. The supervisor keeps running, the row keeps its state with
`sandbox_paused_ms`, the session's egress grant is held (refused, not revoked, since
the harness holds its token in its environment and is the same process when it comes
back), and `placing::Slots` stops counting it against `max_sessions`. Anything sent
to the harness brings it back first: unpause, wait for the sandbox to redial with its
resume secret, release the hold and the grant. A failure at either end releases the
sandbox as before and the session is carried on in a new one. A sweep releases a
sandbox paused for `paused_secs` (bringing it back first, so its processes stop in
order and its last take-back runs); placement releases one paused at least
`[sandbox] paused_min_secs` when its memory is what keeps a session from fitting
(`placing::to_release`). A stopping node leaves a paused sandbox paused and the
session `suspended`; the record keeps the pause time, so the next process neither
reclaims it nor carries it on at start, releases it when the cap runs out, and
brings it back when the session is asked again, starting its harness in it as for
any sandbox the node left running.
`question_status` follows `issue_report_status`'s ownership rule and is dispatched
before the policy is consulted for the same reason.

**Evidence reads preserve ownership.** Candidate lists and detail requests carry
their runner/owner and ordinary channel. Mesh handlers authenticate both channel
memberships, verify the candidate's actual channel and owner, refuse third-node
relays, and bound responses. Peer UI detail never turns a remote ID into a local
action. A peer's settings (its `node.toml`, its provider sign-ins, and the admin
actions it lets a peer take: plugin updates, rollbacks and restarts, authority
grants, reopening a channel to external harnesses and its notifications, repository
recipes, a restart) are visible to every member of the mesh and changeable only with
the operator's word, signed by the operator key the peer pins; each change is
confirmed on your node (or at the mesh's home) and checked again on the peer, which
runs it through its own route.

**What is reviewed is the tree; the commits and the branch are prose.** The
candidate is a tree hash recorded at capture, and every check, verdict and grant
is about that tree. How it reaches the forge is publication prose, like the
description: the agent proposes a commit message and a branch (`message`,
`branch` on submit; a session on the node's placeholder branch gets one named
from its title), the review lists the agent's own commits beside the diff, and
the operator edits either before approving. Under `commits = "squash"`, the
default, the publisher makes one commit holding exactly the reviewed tree, on
the commit pinned at submit — where the branch leaves its base for a new
branch, or what the change's branch holds for an update, including an earlier
squash the agent never had — with the candidate head's author and dates, so a
resumed attempt makes the identical commit. When the agent's own head already
is that commit but for its signature (one commit whose parents are that commit
and, for an update that merged its base, the base it merged; the message
unchanged), its head is pushed instead, so the signature survives; a commit
the publisher makes is never signed. With no `message`, the squash carries
the message of the agent's one commit beyond what it squashes onto, so that
commit ships as written by default; a submission that would squash several
commits with no `message` is refused, and a change's title and description
never become a commit message. The submission's result (`ships`,
`commit_message`, `drops_signatures`) and the review screen both say before
approval which of the two ships, and which signatures a new commit drops. `keep` pushes the agent's commits
as written, unless the operator edited a commit's message (`messages` in the
approved outputs, by the commit's sha): then that commit and those after it are
remade in the publisher with the same trees, authors, committers and dates and
their rewritten parents, so a resumed attempt makes the identical chain. A
commit the branch already holds is not reworded by an update. The message and branch are bound by the publish grant's prose hash
and target like the description, and a deterministic check (conventional type,
imperative subject, length, kebab branch, no tracker keys — each off unless the
repository's entry, the channel's `publish.style` binding or `[publish] style`
turns it on) refuses a submission that breaks it before the card reaches the
operator, and an approval whose edits do.

**An opened change is followed until it closes, and following only reads.** Every
two minutes the node reads each change it opened, using the brokered credential and the
same status call the forge tools make. That covers CI, draft or ready, open, merged or
closed, the review decision, and comments. It records what moved as a `forge_follow`
event on the submitting session, so the event lands on that session's work item too, and
pushes it named ("CI failed on `node`", "marked ready", "2 new comments"). It also
records where the change stands on the submitting session's work item, and the merge
closes that item. The first
look is a baseline, not news. A change that has merged or closed is not read again.
Following never merges, approves, retries or comments. It polls rather than taking
webhooks, which would need the node reachable from the forge. A review with no
submitting session (a harness the operator runs) has nothing to hang the events on and
is not followed.

**A channel can have a failed check handed back to the session that made the change.**
Following starts nothing on its own unless a channel asks it to (`follow_up.ci = true`,
off by default). Then the node acts when every check has settled on the change's current
head, at least one has failed, that head is the revision the node published, and the
change is open. A failure on any other commit does nothing. The node hands the failure
back to the submitting session, naming the checks, the commit and the end of the first
one's log where the forge serves it:
- a live session is prompted;
- one that ended or was suspended is reopened in its own conversation;
- one that cannot be is carried on in a new session on its workspace, started by
  `follow_up`;
- failing that, why is recorded and the change waits on the operator.

What the session makes comes back under the same review id as a new revision, and
nothing reaches the forge until the operator approves it. A grant for the earlier
revision does not cover it. Each follow-up is a `ci_follow_up` event, counted per review
in `follow_up`, and made once per head. At the channel's cap (`follow_up.max`, default
2) the node stops and says so, and the operator can stop it on one change from its review.
Even then, the node never merges, approves, retries a pipeline or comments.

**A pipeline the agent started is followed for whoever started it.** A successful
`pipeline_run`, `pipeline_retry`, `job_play` or `deploy` subscribes its caller to the pipeline it started
(a `pipeline_follow` row, with what the pipeline looked like right after as the
baseline) and says so in its result. The same two-minute tick reads it through the
brokered credential: each job that passed, failed or was canceled is a `pipeline_follow`
event on the session (and so its work item), or on the channel's log for a harness the
operator runs, and the pipeline finishing, failing or stopping at a manual job is pushed
as well. Following ends there, or after a day without movement; playing the manual job
follows it again. It is a subscription of its own, so a pipeline outlives the merge
request whose merge triggered it. Following never retries, cancels or plays a job. An
agent that wants to see it through itself calls `pipeline_wait`, a read that holds up
to 45 s like `review_status` and returns as soon as the pipeline or a job moves, with a
`state` token to pass back so a change between calls is not missed; `until: "finished"`
holds through job moves until the pipeline finishes, and `until: "failure"` until then or
a job fails, so a long pipeline is not one model turn per job transition. A GitHub Actions run
the agent reran (`run_rerun`) or started (`run_dispatch`) is followed the same way, under
the provider `github`: the rerun's result names the attempt it started, the run reads as
pending until GitHub has begun that attempt (so the last attempt's failure is not taken
for this one's), and `run_wait` is its `pipeline_wait`. GitHub names the run a dispatch
started; one that does not (an older Enterprise Server answering 204) leaves the node to
find it as the newest dispatched run of that workflow and branch that was not listed
before the call, and a dispatch whose run never appears is not followed.

**The two forges' tools are kept in step by a table, not by convention.**
`mcp::parity` maps each operation to its GitHub tool and its GitLab tool, or to the
reason one forge has none (GitHub Actions has no manual job to play, and no existing
deployment job to play at an exact SHA), and a test fails when a tool is added to
either forge without that decision. The names stay each forge's own (`pr_*` and `run_*`,
`mr_*` and `pipeline_*`), since those are the names agents know from `gh` and `glab`.
On GitHub the danger in starting CI is the workflow rather than the ref: a release runs
as a workflow on `main`. So `run_dispatch` starts only a workflow `[github] dispatch`
lists for the repository in `node.toml`, and refuses any other before the operator is
asked; refusing tags and inputs naming production, as `pipeline_run` does, is not enough
on its own.

**Publication is two side effects the node cannot take back, so it writes down
what it is about to do before it does it.** Approval imports the candidate into a
fresh publisher repository, pushes the reviewed commit (or its squash), reads the ref back from
the forge to confirm it is actually there, and then opens the change with
exactly the approved title and description — nothing is appended that the
operator did not see. Each step is recorded before it is attempted, keyed on the
review, revision, target and commit — so an attempt a crash interrupted is
resumed rather than repeated: the next attempt asks the forge what the branch
holds and whether a change from it, into the same base, at the reviewed commit,
with the approved text, already exists, and continues from what it observes. A
change at that commit whose text differs, or more than one that matches, is not
guessed between. A comment is recognised the same way, by its approved text.
A forge that cannot be reached, or an answer that does not settle which change
is this publication's, is recorded as `uncertain` rather than reported as
either success or failure. Beside its state, the record keeps which step the
attempt is on (checking the reviewed commit, preparing the commit, looking at
the forge, pushing, confirming the push, opening or updating the change,
marking it ready, commenting, published), since when, and the steps this
publication will run, worked out before it starts: a first commit or a direct
push opens no change, only a squash or a reword prepares a commit, and a
resumed attempt whose push the forge was seen to keep does not list pushing
again. Each step is announced on the node's stream as a `publication` frame
(not forwarded on the mesh), so the review screen ticks through them after
Approve, shows the elapsed time of a slow one, and on a failure marks the step
it stopped at with its reason; a page loaded mid-attempt, or on another
device, starts from the record. The step names are a fixed set and the words
for them are the interface's. The review screen shows the latest record as one of
not attempted (refused before anything spoke to the forge), in progress,
failed, uncertain or published, with its remedy, and says before approval
whether a forge token is bound to the channel on this node — a binding, never
a claim that the token may push. The remedy is **Retry publication**, not a
second approval: it re-sends the title, body and outputs the record holds for
that revision, commit and target, and an uncertain attempt looks at the forge
before repeating anything. A newer revision, a moved branch, another target
or new prose needs a fresh approval, and binding a credential never retries
on its own. Every Git
command that can reach a forge — clone, fetch, ls-remote, push — is built in one
place with a brokered credential or none: an ambient host helper, an askpass
program, or an `ssh-agent` identity can never answer for the node, and there is
no setting that would let one.

What is published reads as the operator's own work. A session's commits are
authored and committed as the account behind the channel's bound forge token,
resolved once per token from the forge's `/user` (GitHub: the profile name and
`<id>+<login>@users.noreply.github.com`; GitLab: the name and the commit
address) and written into the harness's gitconfig; the workspace's own Git
config carries no identity. With no forge token bound, the host's global Git
identity is used, never a name for tracon. Forge API calls name only the HTTP
library as their user agent, and the node adds no trailers of its own, so a
harness's own (Claude Code's `Co-Authored-By`) pass through untouched. A
harness the operator runs is offered the identity by `tracon external show`,
and `submit_review` and the review screen name any commit not authored and
committed as that account. Rewriting one is never done silently.

## Workspaces

**Nothing is bind-mounted into the boundary.** A session names its repository by
its forge identity (`github.com/owner/name`), and its Git history is seeded once,
host-side, into a short-lived clone of the node's managed clone of it: cloned on
demand at the session's start with the channel's forge credential, or anonymously
when the channel has none (a recorded `cloning` event, so creating the session stays
fast; made beside its place and renamed in only once whole), then fetched with a
brokered credential and brought to the forge's default branch under a per-clone lock.
A session that names a forge branch starts from that branch's fetched tip; the clone's
own tree stays on the default. The forge a host is comes from the channel's
credentials (`GH_HOST`, `GITLAB_HOST`), and only failing that from its name. The row keeps the clone's absolute path, so
repository images, caches and `[[repo]]` entries key on what they always did. An
operator's own checkout is not a session source and is refused at create. A session
started on a peer is sent the identity, never the sender's path to its clone: the peer
resolves it to its own managed clone and clones it with its own channel forge credential,
refusing what it would refuse from its own operator (in words that name it) before
anything is written. An older sender's absolute clone path (`…/tracon/repos/<identity>`) is read
as the identity it spells. Files
uploaded in the browser seed a workspace of their own, and a harness the operator
runs submits its worktree through `submit_review`. The seed is copied, never
bind-mounted, into a runtime-owned volume; the copy strips `.git` hooks, replace refs, grafts,
alternates, and `config.worktree` before anything node-side or harness-side reads
it. The harness sees `/work` and no host path. A workspace outlives its session:
resume it, export a checked snapshot, or download it. An export stages the tree
as Git sees it — the repository, and the tracked and untracked files its ignore
rules leave in — inside a container with no network and no capabilities (on
Kubernetes the node stages it from the claim itself, reading the index and the
ignore rules as files and running no Git), so the dependency trees and build
output a session leaves behind are neither the candidate nor a reason to refuse
the snapshot. Every copy keeps what Git records of a file: its bytes, whether it
is executable, and a symbolic link that resolves inside the tree, as a link. An
absolute link, or one that climbs out of the tree, refuses the copy. A workspace is
reclaimed only by an explicit sweep (`crate::gc`), once no unarchived session uses
it; a check run's volume is the one removed as soon as its run is over. Harness config is
materialized into scratch and passed explicitly, so instruction-file discovery by
directory walk stops mattering.

## Channels

A **channel** is the unit of separation: a key, not a row filter. A node not handed
the key cannot read the channel, and a meshed node refuses to start a session on a
channel it holds no key for. Channels carry bindings — which nodes may run them,
which provider, whether they notify, budgets and ceilings, which brokered tools —
enforced at the node, failing closed: a node asked to process a channel it is not
bound to refuses rather than falling back to a default. Bindings are recorded as
data, so "where did this content go" is a query rather than a recollection.

**A node shows the cards of channels it does not hold.** Holding a channel means
holding its key, and with it the channel's credentials, sign-ins, repository records,
clones, documents, memories and session workspaces, and being able to run its
sessions. What waits on the operator is shown on every node all the same: an owner
copies each session row, approval queue, question list, review change and listing it
says on a channel onto `@mesh` as a `Shown` payload (`MeshClient::show_to_non_holders`),
when some member of the mesh does not hold the channel, and such a member mirrors it
under the channel without its key. A member that holds the channel ignores the copy.
Transcripts, records, credentials, documents and memories never travel this way,
so a node that does not hold a channel stores its session rows and its card and
review content, and nothing else of it.

## The hub

A peer with a role, not a service tier: relay (routes ciphertext frames, keyed per
channel) and replica/processor (ordering, the nightly batch, for channels it was
explicitly handed). Both halves are one binary; the relay half never needs plaintext
and the work channel never gives it any.

**The hub can be the always-on node (home).** `[mesh] home = true` makes `tracon serve`
open the hub's stores under `<state>/home` and serve its routes (`/v0/*`: membership,
relay, ordering, the sandbox relay's listen and connect) on `[mesh] home_listen`, a
listener of its own that answers nothing else: the interface and `/api` are refused
there. Home admits the node itself, which dials its own listener when `hub_url` is
unset, and runs no replica, since it already holds its channels as a member. The hub
was kept apart so rented infrastructure never held channel keys or the policy key;
with one operator whose always-on node is trusted like the others, that separation
protects nothing. Every node's requests to the hub may carry `[mesh] home_headers`
(each a broker credential's `TOKEN`, read per request) for an access proxy that wants
a service token; the node's signature is still what authorises it. The relay stays
outside any login proxy: its gate is the TLS pinned to the node and the one-time token
inside it. The standalone `tracon-hub` keeps working for one release.

**A mesh moves home under the operator's signature.** `tracon mesh move-home --to <url>`,
at the home node while it still dials the old hub, signs `tracon-mesh-move/v1` (the
address and when) with the operator key and records it on the old hub (`POST /v0/move`,
any `@mesh` member). From then on that hub refuses writes with `410 Gone`, answers reads,
puts the notice on every response (`x-tracon-moved`) and lets the recording member read
every channel. Home raises each channel's numbering past the old hub's latest first,
then copies members (not the old hub's replica) and frames at their seqs, so no cursor
moves. The hub cannot check the signature, since it pins no key; members do, and follow
only a notice their pinned operator key signed, rewriting `hub_url` and redialling at
once. A member that recorded a forged notice can stop the old hub taking writes, but
moves nobody.

**The hub is authoritative for ordering, never for availability.** Every node holds
a full local replica; reads resolve locally; sessions start with the hub
unreachable. Sync is hub-and-spoke so conflicts are only ever pairwise: site-stamped
writes, hub-assigned global order, HLC last-write-wins per record, tombstones for
deletes. Distributed SQLite options were evaluated and rejected — they all assume a
sync layer that can read the data, which the hub cannot for work channels.

**Trust asymmetry is resolved by key possession, not policy.** The cluster is
rented infrastructure, so the hub is the highest-value target and least-controlled
box at once. Channels the operator shares with it, it opens; a channel never shared
stays ciphertext. Opaque is the absence of a key, not a flag.

**Vectors are not a safe form of encrypted content.** Embedding inversion recovers
source text, so the vector index never replicates: each node embeds its own replica
and searches locally. A hub outage costs the other nodes' writes, not the ability to
search meaningfully. The index is derived state — delete it and it rebuilds.

### Sandbox relay

Fly Sprites is the one runtime that makes a sandbox on a remote provider; by default the
node connects in to its sprites and the relay is not used. With `[runtime.sprites] dial =
"out"` and `relay = true` its sprites reach the node through the hub's relay, and
otherwise at a public address of the node's own. What follows is how the relay works.

A sandbox on a remote provider can dial only what its egress allowlist admits, and a
laptop node has no public address at all. When the hub runs the relay
(`TRACON_HUB_RELAY_DOMAIN`) and a node turns on `[mesh.sandbox_relay]`, the sandbox
dials the hub instead, naming the node in SNI as `<label>.<domain>`: `label` is the
first 32 hex characters of the node id (a whole id is longer than a DNS label),
derived rather than chosen so no member can register another's name. The hub reads
the ClientHello only as far as that name, then forwards every byte it read, unchanged,
onto a WebSocket the node dialled out to it for that one connection, answering an
`open` on the signed listen stream the node holds (`GET /v0/relay/listen`). The node
bridges the WebSocket to its local sandbox listener. TLS is the sandbox's to the node,
pinned to the node's certificate, and the first thing inside it is the run's one-time
token; the hub holds no key for it, so it relays ciphertext it cannot read or answer.

The sandbox reaches the hub by one of two carriers, which differ only outside that
TLS:

- **The hub's own URL** (`[mesh] hub_url`, or on a home node with none, the
  `home_url` members reach it at). The sandbox opens a WebSocket to
  `wss://<hub>/v0/relay/connect`, unauthenticated as a sandbox holds no member key,
  and sends its TLS as binary messages; an empty message is a half-close. This works
  wherever the hub's HTTPS does, including behind a proxy that terminates TLS and
  passes only HTTP and WebSockets (a Cloudflare tunnel). The relay domain is then a
  routing name only and needs no DNS record. Behind a provider's HTTP proxy the
  sandbox goes out through it (`HTTPS_PROXY`, `CONNECT`), where the provider's egress
  allowlist names the hub's host.
- **The relay listener** (`TRACON_HUB_RELAY_ADDR`): raw TLS to 443 on a public
  address, with a wildcard record for the domain pointing at it. It needs a stable
  address and its own TCP port (a load balancer), and cannot sit behind a proxy that
  terminates TLS, but it is the route for a provider whose egress admits only
  addresses or ranges.

What the hub's-URL carrier cannot promise, stated plainly. A sandbox allowed to
reach the hub's host reaches everything at that origin, not just the relay: the
hub's other public routes (`/v0/info`, `POST /v0/enroll/{code}`, rate-limited) and
anything else served there. And a provider's proxy may check only the host name in
`CONNECT`. A hub behind a shared front such as Cloudflare shares its addresses with
every other site on that front, so the sandbox can send TLS naming any of those
sites through the same tunnel (domain fronting). Both are ways out for data, not
ways in: anything reaching
the node still has to present the node's pinned certificate and the run's one-time
token. A provider whose resolver answers any name lets names carry data out
regardless (`dns: provider-open`). For that reason a sandbox reached this way would
report its route as `unverified`, and work that requires `node-only` would not be
placed there.

The mesh's own connection is signed requests and an SSE stream of pokes, which
cannot carry a byte stream, so each relayed connection is its own dial-back rather
than a stream multiplexed inside one: no framing of our own, and each connection
keeps TCP's flow control instead of sharing one window across sandboxes. Only a
node member holding the listen stream is a target; a name nobody serves, a hello
without SNI, a node at its stream limit (`TRACON_HUB_RELAY_MAX_STREAMS`, 16), or one
that does not dial back in 15 seconds is closed without a byte written (on the
WebSocket carrier, a close frame and nothing else). Because the WebSocket route is
public, one client (by `CF-Connecting-IP`, else `X-Forwarded-For`, else its address)
may hold only 8 of the 256 connections in handshake, and a WebSocket has 3 seconds
to send its ClientHello; a sandbox sends it as soon as the upgrade completes.

### Mesh frames

The wire contract is `spec/README.md`, pinned by `proto/` with test vectors. A frame
is sealed then signed; every receiver verifies before opening, so a tampered frame
drops without the decrypt path running. The channel and epoch (or sender and
recipient) are bound into the AEAD associated data, so a re-labeled frame fails to
open. Direct sealing is how enrollment handoffs, credential revokes, policy
bundles, and commands travel. Replay is closed twice (the hub remembers request
signatures, nodes remember frame ids); rekeying is a new epoch handed to the
still-trusted members, with old epochs kept so retained frames open.

Invariants on top of the wire:

- **A node speaks only for itself.** Mirrored rows naming another node than the
  verified sender are dropped and counted.
- **Hub-observed presence.** `is_self` is set by the receiver; `reachable` and
  last-seen come from the hub's member list (a peer is connected while it holds its
  events stream, and seen at its last authenticated request), never from anything
  the peer sends. A hello is the peer's description only, sent when it changes and
  at least every 30 minutes, so an idle mesh carries no traffic for presence.
- **Commands execute as local requests.** A command for a session or provider
  another node owns is sealed to the owner and runs there under the owner's own
  policy, store, and subprocesses; only the ack travels back. A provider sign-in's
  PKCE verifier, the code it exchanges, and the resulting credential never leave the
  owner.
- **The owner authorises the sender, not just the envelope.** Every member is on
  `@mesh`, so a verified sender proves only which node asked. Before a prompt,
  answer, kill, pause or resume runs, the owner checks that the session (or the
  permission's or approval's session or channel) is its own and that the sender and
  the owner are both members of that channel, by the owner's own record. It never
  relays a command on to a third node under its own identity. A provider sign-in,
  a pasted code and a sign-out are admin commands: the owner runs one only from a
  member of the mesh, carrying the operator's word for exactly that command on
  the owner (below). So is an
  answer that is an admin action on the owner (allowing a repository setup
  proposal, a Dockerfile trial or a plugin install or update, or saving an egress
  host for the repository or a fetch pattern to the channel's allow list), decided by the owner's own record of the approval and
  checked once the channel is, so a refusal for the channel leaves the statement
  unspent. The pasted
  code that finishes a sign-in the sender started with a confirmed connect rides on
  that connect's statement (only that sign-in, from that sender, while it waits and
  for at most 15 minutes); a code for any other sign-in needs its own. Then the
  sign-in still needs the sender in every channel it would bind, which are the only
  channels it can take over (a provider credential bound to no channel is the owner's
  alone, and a peer may not start a sign-in that would replace it); a pasted code or a cancel is held to
  the channels of the sign-in the sender started. A sign-out of a sign-in the owner
  holds runs on the operator's word as the owner's own would, naming the sign-in
  and the channels it would leave. Create, verdict, notification, evidence
  and review-detail commands check their own channel as they run, and a verdict
  is decided only by the node that owns the review. A refusal is acked
  to the sender with its reason, logged, and shown as the mesh's last refusal.
- **A peer administers a node only with the operator's confirmation, made where
  the operator is.** An admin command from a peer (a provider sign-in, a read or
  edit of `node.toml`, a reviewer start, an answer that allows one of the owner's
  admin cards, an `admin_request`) runs only from a member of `@mesh` the owner's
  signed node list names. Every one but a read also carries an operator assertion
  (`spec/README.md`): the operator confirmed exactly that command on exactly that
  owner, with a passkey (or by being at the machine) on a node that holds the
  operator key, or at the mesh's home, and that node signed it with the operator
  key. The owner checks the signature against the key it pins (never the sender's
  own key, so any key holder may carry it), that the assertion names it and the
  command it is about to run, that it is no older than two minutes, and spends it
  once. The owner never sees the passkey and never trusts the sender's description
  of the command: the assertion binds the command's own bytes (for an answer, the card, the option and any edited
  arguments). An `admin_request` runs one of the owner's own
  routes as its interface would. There is no list of the routes a peer may reach
  (#1299): a `GET` runs with no assertion, as any member may read, and anything
  else only with one. The route sees the peer as its caller, standing for the
  operator only with a spent assertion, so it keeps its own checks: a route kept
  for an administrator refuses an unconfirmed read, and one kept for the node's
  own machine (`auth::Loopback`: policy signing, the boundary, the service, host
  directories) refuses a peer either way. What never travels, because it means
  nothing over the mesh (`http::peer_routes`): another node's routes
  (`/api/nodes/...`, which would relay the request on under the owner's name) and
  the browser's own sign-in, session and passkey routes. The sender words its
  prompt from the request (known writes by name, any other as its method, path
  and body keys), and the owner gives up on an answer still running past the
  command's time, so a streamed route is never read over the mesh. The owner logs
  what ran and pushes it to its operator, naming the peer and the operator session
  that confirmed it.
- **Every card is answered from any node alike (#1299).** A card held by a peer
  is answered on that peer by the same command its own interface sends, under
  one of the two rules above: channel membership, or the operator's word for an
  answer that changes the node. Nothing a card needs stays behind on the owner:
  a peer's held plugin call is allowed from its page only once the owner's
  plugin has rendered its preview there, read from the owner; the opener a
  review's generated details need is written on the deciding node and carried
  with the verdict, which the owner composes into the description. A control
  that would act on a node that cannot be reached is shown disabled with that
  reason, on every card type, rather than queued or left to time out.
- **A key handoff is taken only from a member.** A peer's `key_handoff` lands only
  for a channel the sender is a member of by the receiver's record (asked of the
  hub once more if the record lacks it, at most once a minute per sender), since a
  key from anyone else would add an epoch the receiver then seals the channel's
  frames under. It carries the channel's shared bindings; the ones a node keeps
  for itself (`external_stopped`, `external_paused`, `notify`) are never taken
  from it. Where the operator key is pinned, the shared bindings are instead a
  record signed by that key (`proto::setting_record`, `channel_settings`),
  carried on the channel (`SettingRecords`) and ordered by when the key signed
  it, so two edits never resolve by arrival; a handoff for a channel with a
  record carries its keyring alone. The channel's launch manifest items and
  channel-wide authority grants are setting records too (`manifest/<kind>/<name>`,
  `grant/<id>`). Which plugins run from a release is the mesh's own setting
  record, on `@mesh` (`plugin/<name>`, `crate::plugin_records`): it pins the
  repository, tag, version and the sha256 of the release's `checksums.txt`, and
  every node installs what it pins with no card, refusing an owner its own
  `[plugins] owners` does not allow. Who is in the mesh is its node list, the
  record `nodes` on `@mesh` (`crate::node_list`): the sorted ids of its
  members, signed again whole as a holder of the key admits or removes a node.
  A node parks a frame from a sender the list does not name (opening it if a
  later list names it) and grants such a member no channel, so a hub that
  admits a node of its own gets it nothing. Such a member is one card for the
  mesh (`crate::unlisted_members`), raised by home when home holds the key,
  otherwise by the key holder with the lowest node id, as an approval row on
  `@mesh` that every member mirrors and may answer (`crate::mesh_cards`). It
  shows the member's binding signature, the frames held from it and the hub's
  word on who admitted it, each labelled by its source. Adding it signs a list
  that names it; declining it signs the record `declined` on `@mesh` (node id,
  sealing key and the hub's `admitted_ms`), and every node discards and then
  drops that member's frames until the hub's record of it changes. Both sign,
  so a peer's answer carries the operator's assertion and is never queued for
  an owner that is away. An invitation is the inviting node's, kept in its
  store (`crate::invitations`): the node polls the hub for an answer itself,
  and an answer raises a card of the same kind (`mesh_admit`), allowed only
  with the fingerprints compared, admitted only on the inviting node, and
  lapsing when the joining node stops waiting. While enrolling, a node has no records yet, so it takes its first
  handoff from the inviter alone: filling the slot returns the id of the node
  that opened it, `tracon enroll` prints that node's fingerprint for the operator
  to compare with the one the inviter printed, and a direct frame from any other
  sender is left for the running node to judge. The hub's replica takes a
  `key_handoff` only for a channel the sender is a member of by the hub's member
  records (signed channel membership, which would not trust those records, is
  not part of this).
- **A command expires when its sender stops waiting.** A command sent with a
  timeout carries `not_after_ms`; past it (with 30 seconds' leeway for clock skew)
  the owner refuses it unrun, so a command the operator was told failed never runs
  later from the outbox. A prompt queued on purpose for an unreachable owner carries
  no deadline and is reported as queued, naming the owner, not as sent. A command
  from a sender on an older build names no deadline and runs as before.
- **A repository's setup is its channel's signed record.** A `[[repo]]` entry for a
  forge identity becomes a record (`proto::repo_record`) owned by a channel, signed
  by the operator key, carried on that channel (`RepoRecords`) and kept by a node
  only if its pinned key signed it and it is newer than the one held
  (`repo_records`). Nodes without the key propose their entries to one that holds
  it (`RepoProposals`); disagreements wait for the operator (`repo_migration`).
  Recipe offers, which staged one node's entry on another for its operator to
  accept, and the credential holds they made, are retired (migration 110). A
  changed record rebuilds the image and snapshot on each node that built the
  repository, removes what the old one built once no open session uses it, and
  each node says how its build stands on the channel (`repo_rebuild`,
  `RepoBuilds`, `repo_build`). An edit on a node without the key is sent to
  the holders (`RepoEdits`, `repo_edit`) and signed there only once their
  operator confirms it.
- **The hello may carry state, not secrets.** A node's models and its provider
  summary (names, states, identities — and a pending login URL) ride the hello,
  sealed to the operator's own mesh. Credential values never do; those move only as
  direct-sealed handoffs.
- One contract version, checked at enrollment. A peer on an older build drops
  payloads it cannot read; senders surface that as "unreachable, or on an older
  build" rather than silence, and as "runs an older build" when the peer's last
  hello named an earlier release. From this build on, a node that cannot parse a
  command still opens it far enough to ack it with "the owner runs an older build",
  so the sender hears why at once instead of timing out.

## Memory and documents

The node owns memory; harness-native memory is disabled. **Bank identity comes from
the channel and project id in the mesh, never from cwd or git root** — ephemeral
worktrees at varying paths are exactly the case filesystem-anchored memory
fragments on.

Two axes: scope (global, client, project, session) and kind. Directives are
human-only and always injected; facts inject at high confidence; lessons inject only
after promotion through the approval queue, batched nightly — curation is the
difference between a memory system and a landfill, and it is the cheapest reuse of
the gate. Hard token cap on injection: oversized context degrades the session it was
meant to help.

Retrieval runs keyword search, because the highest-value lookups are exact, and vector
search beside it where a node is given an embedding endpoint. The two weigh the same:
each brings its best 50, and a hit scores `1 / (60 + position)` in each list it is in
(reciprocal rank fusion), so a `bm25` score is never compared with a distance. For facts,
confidence and age are a third list at half weight. Memories sort by tier before any
score, and each tier is fused on its own, because "directives above facts" is a decision
about whose instructions win, not a relevance heuristic. The embedder is a named endpoint, not a
linked-in model: that is what lets a work channel point at a local server and leave
nothing, while another channel goes through the gateway where its bindings and
ceiling still apply. A channel can name its own (`embed.model`, in Labs), which each node
resolves against its own providers as it does a phase's model. Every vector row records
the model and length it came from: another of either is embedded again, and two models'
distances are never compared, so a search across channels fuses a list for each model.

Documents are the same store, separate table, different lifecycle: long, named,
edited as artifacts, chunked on headings for retrieval but always returned with
their slug. Memories point at documents — a twenty-token pointer beats an injected
page. Session orientation is assembled per session from the corpus, the node's own
facts, and the policy's deny reasons, delivered as a read-only file and recorded as
an event, so the transcript shows what the agent was told.

**Orientation separates tracon's account of itself from the operator's.** The
system orientation is generated from the node's own state: the node and harness,
the item and phase, the tool names this channel serves, the enforced agreements.
It is followed by sections that carry a heading saying they are not tracon's —
*Operator notes*, the standing text on the channel's launch manifest; and *Pinned
documents*, the ones the operator pinned to every session on the channel. A
session that cannot tell a system fact from a human's preference weighs neither
correctly, so the boundary is stated rather than left to be inferred.

**Orientation also reserves its space for the work before the guides.** What the
session is for and what bounds it — the node it runs on, the item and phase, the
plan or the diff under review, the enforced agreements, the operator's directives,
notes and launch customization, and the channel's pinned documents — is
assembled first and is never dropped to make room for
anything else. Other ready work is discretionary and gets what is left of the
context cap, in ledger order.
The cap used to be enforced by truncating
the assembled text, which cut from the end, where the task and the constraints were:
long guides could leave a session a wall of advice and no job. Whatever does not
fit is named — which piece, how much is missing, and the call that fetches the rest —
in the orientation the agent reads and on the event the operator reads. A bare
`trimmed` flag is not enough for either of them: neither can tell from it whether the
thing they needed was one of the things that was left out.

## Work ledger

Beads-inspired, not Beads: ready-work as a deterministic topological order every
replica computes identically, hash ids that two nodes mint offline without
collision, and a `discovered-from` edge so work found mid-session survives the
session. Storage is the node's SQLite, replicated per channel; readiness is derived,
never stored.

**Priority is an integer; the names are configuration.** Higher runs first.
`[[work.priority]]` names the values people pick from (Urgent 4, Priority 3,
Planned 2, Backlog 1 by default) and `[work] default_priority` is what a new item
gets; an empty list leaves plain numbers. Names are read where an item is shown or
written, never stored, so renaming a level renames every item at that value and a
peer with other names reads the same numbers its own way.

**A project is a repository, and an item belongs to at most one.** The project id
is the channel and canonical remote hashed (`corpus::project`), so every node names
a repository the same way; the `project` row that gives it a readable name is
node-local, so a peer's item can name a project this node has not seen. An item
recorded without one (a composed prompt, the operator's form) takes the project of
the first session launched on it. Moving an item between projects edits the column;
the item's id, minted from the project it began in, does not change.

**Agents keep the ledger as the operator does.** `work_list` and `work_show` read
it unattended; `work_update` and `work_delete` are put to the operator, and are
scoped to the caller's channel. Neither closes or deletes an item a session holds:
closing ends the holder, which is the operator's call alone. A session is not
offered `work_close` and cannot close its own item through `work_update`, and
publishing its change does not close it either: publishing marks the item published
(its change's address, the candidate it carries, and `published`), and the item stays
open through CI and review until that change merges. Following the change carries its
state onto the item (`published`, `merged`, or `closed` without merging), and the merge
closes the item and ends the session holding it, a suspended one at once, so a task
ends at merge with no extra step (`end_reason` is `merged`; `item_close` is an operator's
close). A session that published with no item ends at the merge too
(`Manager::change_merged`): the last of the sessions that continued one another, unless
it waits on something or another review of that work is still open. A task ends when its change merges or when the
operator closes it (`POST /api/work/{id}/close`, whatever its state), nothing else.
These columns replicate with the item (sync schema step 11), so every node and
`work_list`/`work_show` read the published-but-unmerged state the same way
(`change.awaiting`: `merge`). The `acceptance` and `accepted_candidate` columns an
older release wrote stay in the sync schema so rows still replicate with older peers,
but nothing reads them, and this release writes `acceptance` as `merge`; as it starts,
a node closes any open task whose change had merged while it waited on an acceptance
(`lifecycle::close_merged`). `work_update` refuses an `acceptance` argument, naming
it.

**Work items are an opt-in structure, not a requirement.** A plain prompt starts
an execute session claiming no item, plan, or review lifecycle at all. Naming an
item is what turns structural enforcement on: picking an item for `execute` gates
on its plan being written (a channel binding can waive that), and closing the item
ends the session that held it. A plan session starts from an item or from a prompt
alone.
Context rot is mitigated by mechanism where the workflow opts in, not by a line
in a markdown file a plain session never claimed to follow.

**A plan belongs to the session that wrote it.** A plan session ends by calling
`plan_write`, which keeps the plan in `session_plan` (one per session, replaced when it
is written again) and records `plan_artifact` with its body, which is also how the
channel's other nodes learn it (`Store::append_mirrored_event`). The execute session finds
it along its lineage: from `continued_from` back to the nearest session that wrote one,
else the latest plan a session of its item wrote (`plans::find`). The execute gate, the
orientation's reserved tier and `plan_read` all read it that way. Older releases wrote
the plan as the document `plan-<item id>` and named it on the item as `phase_plan_slug`:
the migration copies each onto the session that wrote it, the document is still read
where no session is known to have, and nothing writes the slug now. A schedule's plan run
starts on its prompt and writes no item.

**What a piece of work is linked to is recorded state, and its actions are few.**
An item's sessions are the ones that held it. A plain session's are its lineage, meaning
what it continued and what continued it. The links routes (`/api/work/{id}/links`,
`/api/sessions/{id}/links`) give the task, the plan (the session that
wrote it and its hash), those sessions (phase,
state, end reason), their reviews with the request each was published as and its forge
state, and the latest branch: nothing derived and no next step. A session page offers,
by state alone, Execute and End after a plan session wrote its plan; Continue and End
after a session failed, was stopped, spent its budget, was cut off by a restart or an
exhausted provider, or was suspended; and nothing once its work is done. A task page
offers Plan (again), Execute, Close and Delete. Continue and Execute both carry the work
on from the last session's workspace (`POST /api/sessions/{id}/continue`,
`lifecycle::carry_on`), in that session's phase, except that a plan session which wrote
its plan is carried on by executing it. A new direction is typed in the message box once
it runs. End closes the task, or puts a plain lineage away.

When nothing about the work changes (same harness, model, node and runtime) and its
harness can reopen its own conversation, the node carries it on in place
(`Manager::carry_on_in_place_or_handoff`): a held session whose waits were decided, a
Continue after a node restart, a harness's death or a suspension, "Allow and restart
session" after a setup rebuild, and the CI follow-up reopen the same row, with the
node's turn (`origin: node`) saying why it stopped, and keep the row's own
`started_by`, so an unattended session is put away again when it next sits idle.
Anything that refuses (a reopen check, a model the channel no longer offers, a budget
the operator named, a harness that does not start again) falls back to a new session
with the handoff bundle, and `carried_on` on the old row says which happened and why.
A Continue that changes approach, model, harness or runtime, and an exhausted
provider's work, always start a new session.

Otherwise Continue starts a new session that inherits the workspace and not the conversation.
To ask an attempt that ended or was suspended about its own work, the operator writes
to it instead: the same session row is reopened (no `continued_from`, nothing added to
the lineage), its harness starts again on its workspace with `--resume` of the
conversation it recorded, and the message is its next turn, through the usual prompt
path with the budget and policy applied (`conversation_resumed`). Claude Code keeps
conversations under its state directory, which is the session's own state, taken back
to the node with its scratch, so the record outlives the container. A session from
before its state was its own (an upgraded Podman node's) is reopened with its old
scratch volume and its own transcript out of the state every session once shared, which
the node carried out of Podman's `<prefix>-harness-state` into its files store once, at
its first start; the volume is left for `tracon gc --legacy`. When it cannot be restored (the harness kept no
record, the workspace was removed, another session is on that workspace or task, the
harness cannot resume) the page says which and offers Continue. Compact runs the
harness's own compaction (`/compact` for Claude Code, `_tracon/compact` for
tracon-agent) on a live session between turns,
or on one that ended by reopening it for that, and records `context_compacted` as
automatic compaction does. Its `context_compacting` is recorded as the turn is
dispatched, since the harness may say nothing until the compaction is done; the
harness's own start signal (Claude Code's `compacting` status, tracon-agent's
`context_compacting`) is recorded for a compaction it starts itself. A tracon-agent
compaction that found nothing to compact ends its turn as `nothing_to_compact`, and
the log says so.

## Sessions, phases, budgets

Plan, execute, and review are **separate sessions the node spawns**, not phases
inside one — which sidesteps subagent model inheritance entirely, since nothing
is spawned as a subagent of another session's model. A session names its own
model, or the channel's phase binding, the channel's own binding, or the node's
model catalogue fills it in, in that order — resolved once at spawn and recorded
as the session's `model_source`, so a silent default is never undocumented.
Only an explicit model unusable for the channel's bound provider is a validation
failure at spawn; an empty one never is. A provider signed in to several accounts
keeps one model list per sign-in, and a channel is held to the list of the sign-in
that serves it: an explicit or bound model that sign-in does not list is refused at
spawn (`ModelNotOffered`, naming the model, the channel and where the model came
from) rather than failing at its first turn, and a bound one never falls through
to another model. The node's catalogue fallback skips what the channel's sign-in
does not list. A list never fetched, or a provider without discovery, checks
nothing.

**What a session needs depends on what it is for.** Investigating, verifying and
publishing ask different things of a repository, and `GET /api/readiness` (the line
under the composer) says what each lacks before a session is spent finding out. An
investigation needs a node that would start it and a forge repository to start it
in (one not cloned yet is noted, "not cloned yet (will clone)", not held against
it), and nothing else: no checks, no forge credential. Verifying adds required
checks and an image they can run in, since without them nothing the node runs can
vouch for the result. Publishing adds an `origin` on a forge the node publishes to
and that forge's credential bound to the channel. The answer only reads: it builds no image, calls no forge and starts no
session.

Budgets are denominated in tokens (dollars are derived where a provider binding
carries a price) and checked at turn end because that is when a turn's spend settles
— a property of the protocol stated honestly in the interface rather than papered
over; the gateway also refuses a session's model calls once its settled spend plus
the open turn's count reaches the budget. A session at its budget is held, not
ended: it is paused (`session_paused`, source `budget`) with its harness and context
kept, resuming it as it is is refused, and the operator raising the budget
(`POST /api/sessions/{id}/budget`, recorded as `budget_changed`) resumes it. Only the
node that runs a session changes its budget. A harness that exits while its session
is over budget still ends it `killed_budget`. Channels carry daily ceilings enforced at
two points: session start is refused, and the gateway refuses the model calls of
sessions already running, so a running session stops spending and the operator
decides.

**An exhausted provider is a policy, not a failure.** The gateway reads every refused
model call and says what kind it was on the session's `provider_error`: throttling
and outages clear on their own and the harness retries them, an auth failure does
not clear by waiting, and exhaustion (a spent quota, a subscription's usage window,
an empty balance) is the one a channel chooses for, with a per-run override:
`pause` (the default), `fallback` to a named model, or `fallback_then_wait`. The
decision is recorded (`provider_exhausted`: policy, reason, model, next wake) and
the session is fenced like any pause. Its safe boundary is the fenced turn settling,
and nothing resumes or continues before that boundary is recorded. A waiting
session is woken by the node's periodic tick once the provider's own reset time has
passed. The reset is only ever one the provider sent, so a provider that sent none
leaves the session for the operator, because a guessed timer either wakes it into
the same refusal or sleeps past the lift. Before it goes back to work, everything that
would refuse it starting is checked again: the channel, the node, the harness pin,
the model's binding and credential, the ceiling and the budget. If any check fails,
the session is held with the reason. A fallback is a continuation from the boundary,
on the fallback model, with the policy carried over, because a running harness
cannot change model. A continuation already on its fallback has nowhere further to
go.

**A cache read is recorded, never charged.** Each step of a long session resends its
whole context, most of it from the provider's cache; charged as input, a planning
pass on this repository cost 3–4M against a 2M default budget for about 50K tokens of
new work, so the budget measured context length rather than spend. Both sides charge
the same quantity — fresh input, cache writes and output — whatever the provider's
dialect: Anthropic names its cache beside `input_tokens`, OpenAI counts it inside and
says how much, and the gateway brings both to one meaning before it records the call.

There are two sources for that usage and they are kept side by side, per turn, in
one ledger. The gateway counts every model call on the wire and that count is what
budgets and ceilings are charged; the harness reports its own numbers and those are
display until the two agree. At turn end they are reconciled: agreement within
tolerance is recorded, disagreement writes a `usage_mismatch` event carrying both
numbers, and the harness's figure may raise the charge but never lower it. A harness
that saw no usage reports zero rather than "unknown" — so does the gateway, if the
provider returned none — and a turn where calls went out and nothing could be counted
is marked `unmetered` rather than charged zero. Unmetered is not free: it is an event,
a flag on the turn, and a figure the channel's ceiling reports beside the day's
counted spend, because a meter that has silently stopped is worse than one reading high.
A turn the session ends under — stopped, killed, its harness gone — will never be
reported by the harness, so it is settled `interrupted` from the gateway's count
alone; it used to stay open and cost nothing. A Claude Code turn that compacted,
by `/compact` or automatically, leaves its summary requests out of its usage, so it is
counted by what its `modelUsage` rose by when that is more; a rise it cannot trust (no
earlier result in the process to measure from) or a turn that reports nothing is
settled `unreported` the same way, and a `/compact` turn's context size is taken from
the compaction's `post_tokens`, not read as zero. A harness that reports each upstream
request (the native one) is also matched request by request, by the provider's
response id, which the gateway records beside its count: a turn whose totals agree but
that has a request one side saw alone, or the two counted differently, is a mismatch
whose event names those requests. The id ties a request to the turn it was made in,
since the gateway stamps a call when its stream ends, which can be after the next
turn opened.

A ChatGPT/Codex subscription (a provider of shape `openai-codex`) is metered in usage
windows and credits, not per-token prices, so the gateway also keeps what the plan says
about itself. Every answer from the Codex backend, a refusal included, carries
`x-codex-*` headers: each window's used percent, length in minutes and reset time, the
credit balance, the limit's name, and on a refusal why the plan refused (Codex's
reached type, such as `rate_limit_reached` or `workspace_owner_credits_depleted`). The gateway
reads them before the body is passed on, the headers still reach the harness, and one
snapshot per limit is written to `provider_limit_snapshot` beside the call's
`model_usage` row, with the call's limit-shaped `x-codex-*` headers kept raw once so a
field the provider renames is not lost (not `x-codex-turn-state`, the server's
sticky-routing token). A value that does not parse is left out, never guessed, and never
fails the call; other shapes record nothing. `GET /api/usage` (`codex_limits`) and
`GET /api/metrics` (per channel) report the newest snapshot in the window (bounded by
`until_ms` when one is given), preferring the plan's own limit over another, and the
Usage page and the Usage today card show it. These are the plan's own reports as this
node saw them, nothing more: no ceiling is enforced from them, and the ChatGPT
workspace admin console remains the authoritative credit ledger.

Anything checkable deterministically is checked deterministically, between phases,
in a container with no credentials. Model supervision is reserved for judgment with
no test: a cheap model watching an expensive one mostly pays twice to learn what
the test suite would have reported.

## Metrics

Event log, append-only, replicated. Human time is claim/release on approval items —
a browser heartbeat measures tab focus, not attention. Durations are recorded
monotonically on the node that observed them; never subtract timestamps across
machines. The numbers that matter at six months: approvals per accepted change,
tokens per accepted change. Provenance — which model, which prompts, which approval,
which policy version shipped a commit — is a query over data captured for metrics
anyway.

Cost has two halves, kept apart. **Model cost** (inference) is gateway tokens at each
provider's configured `price`, or what the harness reported (`session.cost_usd`).
**Infra cost** is web searches, each at the `[search] usd_per_search` it was sent
under, and sandboxes on a runtime that bills the operator (`Facts::billed`: Fly Sprites),
each recorded in `sandbox_usage` from create to removal at its hourly price
(`runtime.sprites.usd_per_hour`, by default its size at Fly's listed rates, a ceiling).
`[spend] infra_usd_per_day` (live, unset by default) caps a local day's: once reached, no
search is sent, and placement passes a billed runtime over (the walk goes on down the
order, a session that named it is refused with the reason, and checks do not start
there), until the day turns. The predicate is the runtime's declared fact, never its
name. Inference is capped separately, by each channel's token ceiling. Rows older nodes
wrote for their DigitalOcean sandboxes stay in the same table and count the same way.

That is the workflow's own record, served as JSON at `/api/metrics`. What the cluster
needs to decide how big a node must be is a scrape target: `[metrics] listen` (unset by
default, 7425 by convention) serves `GET /metrics` from one process-global registry
(`telemetry`, the Prometheus project's `prometheus-client`), on a router that has
nothing else, needs no credential and takes no input. Its port is refused at load when
another of the node's listeners has it, and a sandbox reaches only its tunnels, never
it. The shipped node NetworkPolicy (`deploy/kubernetes/base/networkpolicy-node.yaml`)
admits only the node's sandboxes, on 7426: an in-cluster Prometheus cannot
scrape 7425 until an overlay adds an ingress rule admitting the scraper alone.

| Family | Labels |
|---|---|
| `tracon_pod_refusals_total` | kind, sizing, reason (`out_of_cpu`, `out_of_memory`, `out_of_pods`, `out_of_ephemeral_storage`, `out_of_other`, `quota`, `unschedulable`) |
| `tracon_pod_start_failures_total` | kind, sizing, reason (`image_pull`, `config_error`, `start_timeout`, `create_error`, `attach_error`, `other`) |
| `tracon_pod_start_seconds` | kind, sizing |
| `tracon_runs_in_flight` | kind |
| `tracon_sessions` | state, phase, harness, repo, channel (from the store at scrape time) |
| `tracon_session_starts_total` | outcome, phase, harness, repo, channel |
| `tracon_session_ends_total` | reason, phase, harness, repo, channel |
| `tracon_session_ready_seconds` | harness, image (`repository`, `harness`) |
| `tracon_session_duration_seconds` | harness, reason (end reason, or `suspended`) |
| `tracon_checks_total` | origin (`review`, `trial`, `verify`), repo, outcome |
| `tracon_check_duration_seconds` | origin, outcome |
| `tracon_preparations_total` | purpose (`check`, `session`, `warm`, `trial`), repo, outcome |
| `tracon_preparation_duration_seconds` | purpose, outcome |
| `tracon_take_back_duration_seconds` | kind (`session`, `prepare`, `fetch`, …), outcome (`ok`, `failed`, `timed_out`) |
| `tracon_image_builds_total` | image (`base`, `session`), repo, outcome (`built`, `failed`, `transient`) |
| `tracon_image_build_duration_seconds` | image, outcome |
| `tracon_gateway_requests_total` | provider, model, channel |
| `tracon_gateway_tokens_total` | provider, model, channel, type |
| `tracon_build_info` | version, runtime |

The cardinality rule: a label value comes only from an enum, a configured repository,
channel or provider, or the model catalogue (a model outside a provider's catalogue is
counted as `other`, so a harness cannot mint series by naming models). Never a session
id, pod name, review id, branch, prompt, path, error text or credential: those never
recur, and a series that never recurs is churn in the store and useless to `rate()`.
Per-session drill-down is already the cluster's, by joining its per-pod series to
`kube_pod_labels` through the pod labels above. Histograms carry fewer labels than
counters. `repo` and `channel` are the same sanitized values the pod labels carry.

## Clients

Every node serves the same embedded SPA; a client is a matter of shell.

- **No session state in the shell.** Sessions live in the node; a client crash is a
  reconnect, never lost work. Unsent prompt drafts are held by the node per session:
  saved on a debounce, handed back to whichever screen next opens the session, cleared
  by dispatching the prompt and by nothing else, and never delivered to the harness on
  their own. A review's unsent reason and edited prose are held the same way
  (`/api/reviews/{id}/draft`), with the revision they were written against, until a
  verdict is recorded; each save names the version it was made on, and a save on any
  other is refused with what is there, so two devices are shown each other's draft
  instead of one overwriting the other. The one exception is an in-progress diff edit,
  confined to the desktop browser's local storage — the surface least likely to be
  evicted.
- **The phone is not a node.** No replica, no keys at rest. It reaches a node
  directly over HTTPS with a session cookie; the hub never talks to a browser. A
  backgrounded PWA cannot hold a socket, so notifications are Web Push — sealed to
  the phone's own key, sent by every node the phone subscribed at, deduplicated by
  tag. Pushes are hints; the queue is the truth.
- The service worker caches the shell and never `/api`: a cached queue you cannot
  act on is worse than an honest "cannot reach the node".
- The desktop app is a tray client and an installer — it holds no session state and
  runs no node itself. It puts the node under the user's service manager, installs
  the CLI the unit runs, and after an update moves both onto the version it carries
  once no session is running. A node an earlier version spawned as its child is
  stopped once, before the service takes the port.
- **An update is installed only with its build provenance verified.** Beside the
  release digest, the app checks the GitHub attestation that `release.yml` on `main`
  signed, with a digest-pinned `gh` it carries as a resource. The code around that
  `gh` (the bundle fetch under a size cap, the exact policy flags, and a lookup of
  an artifact's attestation by digest) is the `attest/` crate, shared with the node,
  which is to verify plugin releases the same way.
- **One window, and it is the privileged one.** The main window is the node's own
  interface, and it holds the commands that install the CLI, install updates and
  restart the node — commands the node itself must never have, because a session
  inside the boundary would then hold them too. Its capability names the loopback
  origins it loads and nothing else, and an `http(s)` link off them is handed to the
  system browser by the app's own navigation handler, in Rust, so reaching the browser
  is not a capability the window holds. Both are asserted by test against the
  manifest.
- The interface talks only to the node that served it; that node mirrors peers and
  forwards commands to owners. A verdict executes on the owner, because staleness
  and publishing need the owner's worktree and broker. A review reaches its channel as
  events, in metadata alone: opened, revised, claimed, unclaimed, closed (with the
  outcome). The owner works them out from what it last told the channel, so
  republishing its queue, or an operator reading a review, sends nothing unless
  something changed. A review's diff and description, and its checks, evidence,
  staleness, reviewer and forge intent, stay with the owner: opening a peer's review
  watches it, the owner answers once with the whole detail (a diff too large for a
  frame is cut at a line, saying so), and pushes what changes in it to each watcher
  directly while the watch holds. The review page renews the watch while it is open;
  it lapses after two minutes unrenewed, when the watcher becomes unreachable, when the
  page releases it, or when the review closes. A watching peer counts as a claimer, so
  the owner's claim stays fresh while someone has the review open anywhere. The owner
  answers only for a review it holds, on a channel both nodes share. An owner that
  cannot be read, or that has moved on to a revision not yet mirrored, is said to be,
  rather than shown as an empty review. A mirrored review's state is only ever what its
  owner sent: opening it, the claim sweeper and a restart's publish reconciliation
  leave a peer's copy alone. The `closed` event carries the outcome, so a node learns a
  decision from the hub without asking an owner that may be asleep in turn; a review a
  snapshot no longer lists and no event closed is read again from its owner, and one
  whose read failed asks again when the owner returns.
- **The attention count is actionable human decisions, and nothing else.** Everything
  parked in the operator's bay is sorted into three lanes before it is counted: what a
  person can decide now; what the agent holds (a review being revised, a request that
  lapsed into its default denial); and what something outside this node holds (a
  publication in flight, an outcome to reconcile, a node that has to come back first).
  Only the first lane is counted, in the rail, on the home and per node, from one
  classification so those three can never disagree. The other two keep their threads,
  each stating why it is not yours: a smaller number earned by hiding work would be
  the same defect in a new place.
- **A permission card carries the intent of the session that asked.** The node joins
  each waiting request to its session and work item — item, phase, channel, branch,
  the session's own state — and the card links into both. Answering "may I run this"
  by first opening the session to find out what it was for is most of the cost of the
  interruption. Expiry is shown as what it is: once a request lapses the card offers
  no answer, because the node has already denied it and recording a deferral as
  consent is the one thing the gate must not do.

## Reaching a node

Three surfaces, three answers, and the differences are the point.

- **The harness** gets a separate listener with a per-session bearer token and no
  operator API: a harness that finds the forward cannot drive sessions.
- **The operator on the node's own machine** is the operator by definition: a
  local request is answered with no credential. Local is one test
  (`http::auth::is_local`) behind the guard, the `Loopback` gate and every
  `local` flag the interface reads, and it asks more than the peer address. A
  reverse proxy on the same host (`tailscale serve`, cloudflared, a pod's
  sidecar) connects from `127.0.0.1` too, and a peer-only test made every caller
  behind it the operator, cookie or not, on the routes that rewrite `node.toml`.
  So a request is local only when the TCP peer is loopback, it carries no
  forwarding header (`Forwarded`, `X-Forwarded-*`, `X-Real-IP`, `Via`, and the
  CDN, Envoy and Tailscale client headers), its `Host` and any absolute target
  name `localhost`, `127.0.0.0/8` or `::1`, and its `Origin`, if any, is an
  HTTP(S) loopback origin with the same host and port as that `Host`. A page on
  another loopback origin (the document preview listener, a dev server on another
  port) is another site: it can send a simple cross-origin POST without a
  preflight, so it must not count as the operator. The Host and Origin checks
  are also the DNS-rebinding defence. The `Host` port is not compared with the
  bound port, so `kubectl port-forward` to another local port and the Vite dev
  server stay local; a proxy that rewrites `Host` presents the bound port
  anyway. There is no list of trusted proxies. What the test cannot see is a
  same-host relay that strips forwarding headers and rewrites `Host` to its
  upstream, which is by construction a request from the machine; proxies in
  front of a node must send `X-Forwarded-For`. Nor can it see a layer-4 relay
  of the operator port (`tailscale serve --tcp`, `socat`, `ssh -R`, `kubectl
  port-forward --address 0.0.0.0`): it adds no header and a non-browser client
  behind it chooses its own `Host`, so it is local. Don't relay the operator
  port that way.
- **`[auth] public_origin`** is the name the node answers to from elsewhere:
  an `https:` origin on a domain name (plain `http:` only for `localhost`),
  normalised at load. An IP address is refused, loopback included, because a
  passkey's relying-party ID must be a domain and browsers refuse WebAuthn on
  an IP-literal origin. It is not a credential and does not widen what is local. The push
  subject falls back to it when `[notify] contact` is unset, and it pins the
  passkeys' origin and relying-party ID. Unset, every passkey route and every
  remote admin action refuses (`step_up_unavailable`, `no_public_origin`): the
  node will not guess which origin its passkeys belong to.
- **The operator from anywhere else** needs the token, exchanged for an HttpOnly,
  Secure, SameSite=Lax cookie — a cookie because `EventSource` cannot set headers,
  Lax because a push notification's deep link is a top-level cross-site navigation.
  Only hashes of the token and of each cookie are stored, so reading the database
  mints nothing. Reissuing the token revokes every client in the same transaction.
  Secure means HTTPS is a requirement, not a recommendation, and the interface says
  so rather than looping. A login link may carry the token in the URL fragment —
  never the query string — because fragments are not sent in requests and the app
  strips them before anything renders.
- **An admin action from anywhere else also needs a passkey** (`http::passkey`).
  The cookie is enough to use the node, not to change who may use it or what it
  lends: setting or removing the operator token, authority grants, credential
  import, share and forge tokens, provider keys, sign-ins and channels, channel
  bindings, boundary setup, mesh invitation, admission, removal and hub sharing,
  reopening a channel to external harnesses, giving a repository's setup to a
  channel and choosing between nodes' setups, and passkeys themselves. So are
  the approval answers that change the node rather than let one call run:
  allowing a repository setup proposal (it writes the `[[repo]]` entry),
  allowing a Dockerfile trial (a networked build outside the boundary),
  allowing an egress host for the repository, saving a fetch pattern to the
  channel's allow list, and allowing a plugin's install or update card. Most peer commands are authorised by channel membership; the
  admin ones (a peer's provider sign-ins, its `node.toml`, answers that
  allow its admin cards, and its routes other than reads) need the
  operator's word, an assertion signed by the operator key the peer pins
  (see [Mesh frames](#mesh-frames)). Each handler takes an `AdminAction` extractor, which
  reads the body once and hashes the request it is about to run:
  `op_hash = sha256("tracon-admin-op/1" | method | path and query | If-Match |
  sha256(body))`. Without a proof for exactly that hash the request is refused
  with a typed `step_up_required` carrying an assertion challenge bound to it;
  the interface asks for the passkey, posts the assertion, gets back a proof, and
  sends the identical bytes again with the proof in `X-Tracon-Step-Up`. Challenge
  and proof each live two minutes, are spent once by a conditional `UPDATE`, and
  belong to the cookie session that asked: a proof is useless with another
  cookie, on another request, or a second time. The proof is stored as a hash.
  A bearer token never confirms anything off the machine, because a
  confirmation belongs to a cookie session and a bearer request has none; the
  remote CLI's admin commands are refused with that reason. A local request
  passes without a passkey: the node's own machine, including `kubectl
  port-forward`, is the recovery root. The verifier is `webauthn-rs` (OpenSSL
  built from source, so the static musl build stays static): attestation
  `none`, user verification required, a discoverable credential preferred and
  no attachment pinned, so a synced phone passkey, a hybrid phone across the
  room and a security key all work. Every `node.toml` write is one of these
  admin actions too, including the whole-file `PATCH /api/config`, where the
  prompt lists the keys the save changes (see [Editing from
  elsewhere](#editing-from-elsewhere)). What remains loopback-only acts on the
  host rather than on configuration: skill import from a host directory, policy
  signing and installation, the service lifecycle, the storage sweep and the
  boundary re-check.
- **Pairing enrolls the first passkey.** Spending the token stamps the session's
  `paired_ms`; for fifteen minutes after, and only while no passkey is
  enrolled, that session may enroll one without confirming. The insert itself
  is conditional on the table being empty, so of two freshly paired clients one
  wins. After that, adding a passkey is an admin action, so a token that leaks
  later (a photographed QR) buys a cookie but not admin. Rotating the token
  ends every session and every ceremony in flight and keeps the passkeys, so it
  never reopens the window. Removing a passkey cancels every outstanding
  ceremony and proof. Losing every passkey is recovered at the node: remove
  them there and pair again (see `docs/RECOVERY.md`).
- **A window without passkeys borrows a browser's** (`http::device`, shaped like
  RFC 8628 device authorization). The desktop app against a remote node is the
  case: its webview has no WebAuthn on Linux (webkit2gtk) or in an unsigned
  macOS build. To sign in, the window posts `/api/auth/device` (public; ten
  asks per address per five minutes, four waiting per address and sixteen in
  all) and gets a secret `device_code`, an eight-consonant `user_code`, and
  `approve_url = <public_origin>/#approve=<id>`, which it opens in the system
  browser or shows as a QR. The ID rides in the fragment; the secret is in no
  URL and is stored as a hash. A browser signed in to the node opens the
  address and shows what the asker claims to be, its address and when it
  asked (for a step-up, also the asking session's short ID and what approved
  that session), but not the code: the operator types the code the asking
  window shows, compared in constant time, and the third wrong one denies the
  request. That is what ties an approval to the window in front of the
  operator rather than to a link someone sent them (RFC 8628 §5.4). Approving
  is itself an admin action, bound to that request alone: `sha256(
  "tracon-device-approval/1" | id | user_code | kind | op_hash)`, so off the
  machine it takes a passkey assertion for it, and no cookie (including the
  asking window's own) approves anything by itself; at the node it needs none.
  The window polls `/api/auth/device/token` and is answered
  `authorization_pending`, `slow_down` (its interval raised five seconds),
  `access_denied`, `expired_token` (ten minutes) or `invalid_grant`, until it
  collects, once, a new session cookie scoped like a login's. The code is
  looked up before any limit applies, and only polls whose code answers to
  nothing meet the per-address and global poll limits, so junk cannot block a
  window that holds a real one. That session
  records `delegated_from` (the approving session's short ID, or `local`),
  lives 30 days rather than 90, never has `paired_ms`, so it cannot enroll the
  first passkey, and its sign-in is pushed to the operator's devices. For an
  admin action, a window refused with `step_up_required` posts its challenge
  to `/api/auth/device/stepup` instead of asserting. Only a challenge the node
  opened when it refused a request carries that request's description
  (`webauthn_challenge.action`, `.summary`), and only such a challenge becomes
  an approval: one asked for by operation hash alone, with no refused request
  on record, is refused, and the window sends the request again for a fresh
  refusal. Nor can approving a device request be delegated in turn: its
  challenge (and any fresh one for the same operation) is marked
  not-delegable, so the approving browser's own passkey answers it. A
  waiting request is also a card on `@mesh` (`device_cards`): one per node
  for every open sign-in, said again in place as requests open and close, and
  one per step-up, so it is counted and pushed on every listed member (a
  sign-in card at most once in five minutes, as its count rises). Answering
  the card is the approve page's decision: the code first, then this node's
  passkey, or from a peer the operator's assertion for exactly that answer,
  typed code included, which no device approval may make (home is asked with
  `own=1`), never queued for a node that is away. Deny may be queued. Every
  agent- or client-supplied word that reaches a prompt or the approval page
  (a host, repository, Dockerfile, user agent) is stripped of control, format
  (bidirectional, zero-width) and separator characters and bounded, and an
  answer that edits an approval's arguments names the edited keys first in
  its summary ("Edited host: Save …"). The approval takes the operation, request and summary the node
  recorded, is bound to the asking session (three waiting at most), and the
  poll (accepted only from that session) collects a proof for the original
  `op_hash`, with the same single-use, two-minute and session rules as one
  from an assertion. A bearer token neither approves nor asks for a step-up.
  Rotating the token or removing a passkey revokes every approval not yet
  collected; rows stay a day after they settle as the record of who approved
  what, and the log keeps each decision. The address an approval shows and
  the limits key on is the TCP peer, or, when that peer is loopback or in
  `[auth] trusted_proxies` (an ingress controller's pod network, say), the
  rightmost `X-Forwarded-For` entry that is not itself a trusted proxy. It
  only tells callers apart; it never makes a request local.

## Constraints

- **Single user.** No tenancy in the auth model; one human holds keys. Channels are
  cryptographic separation of one operator's contexts. Recorded so nobody, the
  author in a year included, retrofits multi-user onto it.
- **No business domain.** Clients, invoicing, and time billing live elsewhere.
- **Bootstrap.** The node is developed by agents running inside it, so a documented
  path to running a harness outside the system is maintained, and rebuilding the
  node is a host-side recipe, the CLI's or the desktop app's. Restarting it is also
  an administrator's call on the node's HTTP API (`POST /api/admin/restart`), so a
  node in a pod or reached from a phone can apply its own configuration; it is never
  a tool, and it needs an administrator (at the node, or confirmed with a passkey),
  so no session inside the boundary performs it. A harness outside
  the boundary runs as the operator and could; see
  `reference/external-harness-notes.md`.

## Out of scope

- Multi-user tenancy or a team product.
- Federated work marketplaces, reputation scores or agent organization charts as
  product goals.
- Plugins loaded into the node's process. A plugin is an executable the node
  supervises and brokers; it never runs in the node or draws its approval surface.
- A model or agent loop inside the node. `tracon-agent` runs its loop in the boundary,
  as `claude` does.
- Inbound webhooks. Nothing outside the mesh starts work by calling the node; an
  operator who wants that calls the API or the CLI from their own automation.
- A general-purpose multi-harness framework: a few concrete adapters behind one trait,
  not a plugin system for harnesses.
- Required tracon configuration files installed into project repositories, or any other
  requirement on a repository made for tracon's sake: an endpoint or header, a seeder, a
  tool in its image.
- Publishing shown work to the forge.
- A declarative browser scenario language run by the node; the agent drives the browser.
- Intercepting TLS to attach credentials; a credential is lent only where the client
  points at the gateway.
- A full IDE, general file editor, or per-project editor configuration.
- Business-domain features such as invoicing and billing.
- Arbitrary host execution through the node API. Service and CLI installation remain an
  explicit desktop or CLI operation; file imports use a picker or upload flow. A node
  restart is the one lifecycle action the API takes from an administrator, fixed in
  what it does (`POST /api/admin/restart`: drain, then the supervisor's own restart, or
  exit for the kubelet), so `node.toml` changes apply without `kubectl exec` or a shell
  on the host.

## Current limitations

- A session runs on the node's own runtime or on a mesh peer's, nowhere else. A node
  whose boundary is not verified, or that is full, refuses the session with why; there
  is no cloud runtime to take the overflow. DigitalOcean sandboxes were removed, and
  the keys that configured them are ignored with a line in the log.
- Sandboxes run on the stock base on every runtime, so a repository's toolchain is its
  `[[repo]]` `build` steps (or a Dockerfile `FROM ${TRACON_SANDBOX_BASE}`) on
  `tracon-sandbox-base`, and a repository with none runs on the base itself. A node's
  `[sandbox] build` steps make a tools image between the two, which every repository
  image, and every repository with none, then starts from. Required
  checks and a session of either harness run in that image, after the preparation, and
  a session reaches the registries its repository opens to sessions (`session_egress`).
  The image is built by Podman, by `container` on Apple (its `build` steps in a root
  sandbox that is then committed, every step again on each rebuild), or on Kubernetes by
  a BuildKit daemon the deployment runs (`[runtime.kubernetes.builder]`) and pushed to a
  registry; a Kubernetes node without one builds nothing, and its repositories run on
  the base. A
  superseded image is removed only when nothing still runs from it under Podman; a
  registry's copy is deleted by digest, and frees space only when the registry's garbage
  collection runs. No other node reuses a pushed image: each node builds and pins its
  own.
- A run's dependency cache and each check's tree are copies. Where the runtime's storage
  has no reflinks they are full copies, made once per run and once per check. Checks
  start from the warm dependency cache made when the node builds a repository's image,
  but keep no build output: every run of a compiled project's checks builds from nothing
  (measured on tracon, a warm build output saved about 35 s of a 13-minute `just check`,
  since Cargo rebuilds the workspace's own crates either way). Sessions keep theirs, but
  only Cargo's is moved out of the tree; a bundler's cache inside `node_modules` lives
  and goes with the workspace.
- A per-client egress grant (a session's, a preparation's) filters by host, not by
  method: a registry that accepts uploads accepts them from the client that was granted
  it.
- macOS releases are unsigned (the publisher holds no Apple Developer ID) and are
  authenticated by GitHub build provenance instead, so Gatekeeper asks once on first
  open (right-click Open, or System Settings > Privacy & Security > Open Anyway).
- The Kubernetes backend **drops** denied egress rather than refusing it. A
  NetworkPolicy has no reject verb and no portable CNI option turns a drop into an ICMP
  or RST refusal, so what Podman gets from having no route out has to come from the
  cluster. Until one that can express it is configured, a sandbox pod has no protection
  against a tool that dials around its tunnels with no timeout of its own.
  `check-boundary --deep` measures the same bound on both backends. It fails Podman if
  it drops, and on Kubernetes records the drop as the runtime's limitation rather than
  failing.
- A skill package is text. `SKILL.md`, scripts and text assets are staged into
  node-owned storage; a file that is not valid UTF-8 is refused at import, because the
  node carries the contents rather than a reference to them.
- Nothing reaches into the boundary. A provider that delivers webhooks through an
  outbound forwarder (`stripe listen`) works with egress and a credential, and an OAuth
  callback lands wherever the browser that followed it runs; a provider that must reach
  a public URL has no route in.
- What an agent shows is its own account, not verification: the node vouches for the
  revision and the required checks, not for a screenshot.

## Data lifecycle

Encrypted snapshots of the hub's volume to object storage, with a restore path that
has been exercised — hub failure without a tested restore costs years of context.
Retention is decided (2026-09-29): the node keeps everything, and the operator deletes
by hand, or on a schedule the operator sets; only runtime storage, never session rows,
logs or evidence. `[gc]` runs `tracon gc --apply` on a timer (off unless `every_secs`
is set), first archiving this node's own ended sessions untouched for
`archive_ended_after_secs`, save one whose review is open or whose publication is not
settled, as approving or publishing reads its workspace again. Settings → Nodes shows what the node holds per kind (rows counted from the
store, directories measured on disk; plugins by their builds, each one's data by
channel, and its logs), where each kind that has a real delete is
deleted, and what that delete does beyond the node; the Nodes screen carries the
serving node's total. Documents, memories and work items delete one at a time and
replicate the delete as a tombstone; workspaces and harness state go through Runtime
storage once their session is archived, by hand or on that schedule; the artefact stash
(`stash_put`, `stash_get`: bytes for sessions only, never mounted into a check or a
preparation) evicts its least recently used entries past 1 GB per repository; sessions, their logs and evidence have no
delete. Tombstone semantics wait until replication makes a
propagated delete matter, and that decision is due before it does. Plain-text export for every kind: no format readable
only by this binary. Documents export as plain Markdown and import back by filename
alone; a session package is JSON that `tracon session show` renders with nothing
running; the whole node exports as data contract v1 (`node/src/contract.rs`,
`docs/reference/data-contract.md`), every table placed under a kind or omitted with a
reason, signed and read by `tracon data show` with nothing running; the vector index is derived and is rebuilt rather than restored.
`RECOVERY.md` is the operator's copy of this, including the way out through a
harness run directly and what that costs.

A harness session's own state lives in the session's scratch volume and goes with its
runtime storage. So do the contexts it saved before each compaction and each restart of
its harness (`session::saved`: the log rendered as text, the harness's own transcript,
and the session's scratchpad, under `saved/` where no sandbox mounts them), so a
compacted context summarises something that still exists; they are read back and
exported through the session's API. `tracon-agent`'s journal is the one piece of it the node reads back,
when it relaunches a harness that died (see Harness control); nothing restores a
session's state across a node restart, and a session cut off by one is carried on as a
new session on the same workspace.

## Open questions

1. **Tombstone semantics.** Retention is keep-and-delete-by-hand (see Data lifecycle);
   how a delete propagates across replicas is undecided and waits on the mesh work.

## What rots and what does not

The parts of this system that will rot are the harness adapters and anything
tracking harness features. The parts that keep paying are the credential broker, the
brokered tools, the review gate, the corpus, and the ledger. Build so that when the
orchestration layer becomes obsolete, the corpus and the ledger outlive it.
