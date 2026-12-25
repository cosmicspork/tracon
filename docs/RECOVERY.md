# Recovery

The node is developed by agents running inside it, so a bad build must not lock
the operator out of the tool needed to fix it. This is the documented way out
and back: how to keep working on a tracon-managed workspace when the node is
down or a session is stuck, and how to rebuild the node itself from a backup.

**This is a recovery route, not a second supported harness.** Everything below
runs the harness as the operator, outside the boundary, with the operator's own
credentials — which is exactly what tracon exists to avoid doing routinely. It
is written down because a recovery path that has never been described is not a
recovery path. Use it to get unstuck, then come back through a session.

The shape is always the same three steps:

1. Get the work out of tracon.
2. Run the harness directly against it.
3. Bring the result back as a new session, and let the gate apply to it.

## 1. Get the work out

**With the node running.** A workspace outlives its session, so nothing has to
be rescued from a live harness:

| | |
|---|---|
| the files | `tracon session download <id>` — a zip of a session's files, uncommitted ones included; `<id>` is the session's id, prefix or name, or an imported workspace's id |
| the documents | `tracon doc export <dir>` — plain `<slug>.md`, archived ones under `archive/` |
| an HTML document | Documents → download (the original file, or a ZIP of the bundle) |
| a candidate and its evidence | a session's export: a signed package, readable offline (below) |

**With the node not running.** The workspace is a runtime-owned volume rather
than a directory in the operator's home, so reach it through the runtime:

```sh
podman volume export tracon-workspace-<workspace-id> -o work.tar
```

The workspace id is the one the session row records, and `node.db` still has it
with nothing running. On the Kubernetes backend the volume is a directory of that
name on the node's state claim; on the local backend used by tests it is
`local-runtime/tracon-workspace-<workspace-id>` under the state directory. The `[docs] export_dir` mirror, if it is configured, is
already on disk and needs nothing running at all.

A workspace or harness-state volume that `tracon gc --apply` removed is gone;
the sweep only takes those of archived or vanished sessions, so export one first
if it may be needed. With `[gc]` set in `node.toml`, the node runs the same sweep
on its own timer, and with `archive_ended_after_secs` it first archives this node's
ended sessions untouched that long (never one whose review is open or whose
publication is not settled): export a session's workspace before then, or leave
`[gc]` unset. `tracon gc` and **Settings → Nodes → Runtime storage** say when
the last automatic sweep ran, what it did, and when the next one is due. Session
rows, their logs and evidence are never removed by it.

Often the fastest answer is none of these: an execute session that submitted
anything has a branch on the forge, and that branch is a normal clone away.

## 2. Run the harness directly

Claude Code is an ordinary program. Run it in the checkout or the unpacked
workspace, with the operator's own configuration and credentials:

```sh
cd <the work>
claude
```

It reads nothing of tracon's: it uses its own login and configuration. (`tracon-agent
--standalone` runs too, against a model you name, with no permission gate; see
`agent/README.md`.) That is the point — nothing in tracon is required for this step, which is what makes
it a recovery route rather than another feature to keep working.

**What does not apply while you work this way:**

- **The boundary.** No container, no network policy, no runtime-owned volume.
  The harness has the operator's filesystem and the operator's network.
- **The gateway.** Model calls go straight to the provider on the operator's
  key. No egress allowlist, no per-session mediation, no channel ceiling, and
  no tokens counted against a budget.
- **Policy.** Nothing is refused with a reason and nothing reaches the queue as
  a card. Every decision is the operator's, in the moment, unrecorded.
- **The broker.** The harness holds real credentials, because they are the
  operator's own and they are on the same UID. Anything it can read, it can
  read.
- **The record.** No session log, no provenance for the commits, no metrics.

If the node is up and the problem is a stuck *session* rather than a broken
node, prefer the middle road: `[external]` gives a harness you start yourself
the node's tools — the forge, the tracker, the ledger, documents, memory, and
`submit_review` against your own worktree — without the operator ever handing
it a credential. It gives up the boundary and nothing else, and the work still
lands through review. `tracon external show` prints the line to register it.
`docs/reference/external-harness-notes.md` says what that mode costs.

## 3. Bring it back

- **Documents.** `tracon doc import <dir>` reads back exactly what
  `tracon doc export` wrote, by filename: no ids, no manifest, nothing tying
  the files to the node that wrote them.
- **Code.** Workspaces → import the files; the node copies them into a fresh
  runtime-owned volume (never a bind mount, Git metadata refused) and a new
  session starts on that workspace. A package exported from a session imports
  the same way and keeps the candidate's identity, its evidence, and the
  documents and memories that went with it.
- **The change itself.** Submit it from a session, so the checks run in the
  boundary and a review session reads the diff. A diff made outside has no
  check evidence and no review history; running it through the gate is how it
  gets some.

**What is permanently lost for the work done outside**, and cannot be
back-filled by the import:

- the audit trail — which model, which prompts, which tool calls, which
  approvals — for everything done in the direct harness;
- budget and usage accounting for those tokens; they were never the node's to
  count;
- review evidence for changes made outside: the container checks did not run,
  and the revisions the operator did not submit have no decisions on them;
- provenance for any commit not published through the node.

This is acceptable precisely because it is bounded and visible. The gate is on
the *publish*, not on the editor: a change that came in this way still cannot
reach the forge without a review session and an authorized publish, so the
worst case is a change with a thin history, not an unreviewed merge. What would
not be acceptable is making this the ordinary path — at which point the
guarantees are gone and nothing says so.

## Migrating a node off a retired harness

tracon has retired two harnesses. Its first was omp, removed at the 2026-09-13
cutover to OpenCode; OpenCode was removed in its turn once `tracon-agent` ran the
models it had (the Codex subscription, local and OpenAI-compatible providers).
Versions before the omp cutover wrote `node.toml` in full, so a node may still say
`[harness] id = "omp"` without anyone having chosen it, and an OpenCode node says
`id = "opencode"`.

The node migrates that file the first time anything loads it — `tracon serve`
under the service, `tracon setup`, or any other command — and logs a warning
naming what it changed:

- `[harness] id` becomes `"claude"`, and a pinned `version` is cleared (empty is
  the version this node's harness bundle carries);
- `[boundary] harness_image` and `[runtime.kubernetes] harness_image` are
  removed only when they are a retired harness's own defaults
  (`localhost/tracon-harness`, `localhost/tracon-harness-opencode`, and their
  `ghcr.io/cosmicspork/…:<tag>` counterparts); an image you chose is kept, and
  ignored with a line in the log, since neither key configures anything now. A file
  that names one of those images under a supported id is migrated for the image
  alone.

The original is kept beside it as `node.toml.pre-omp` or `node.toml.pre-opencode`
(written once, never overwritten). Keys the file did not have are left out, so they
keep following the defaults; comments in a hand-written file are not carried over,
which is what the backup is for. A harness id that is neither retired nor supported
is still refused at startup rather than guessed at. A `[ui]` or `[launch]` table,
which configured OpenCode's web interface and its plugins, is ignored with a warning.

What is left is two steps, and neither is needed for the node to serve:

```sh
tracon setup                       # retires omp's leftovers (the node builds its images itself)
tracon session archive-legacy      # puts the retired harnesses' sessions away, read-only
```

Until the second runs, the node logs how many sessions of each retired harness are
unarchived at every start: the ones that never ended still read as running, which
holds up anything waiting for the node to be idle — the desktop app's restart onto
a newer node after an update among them. `tracon gc` lists what OpenCode left in the
state directory (`opencode-ui/`, `opencode-state/`, `opencode-state-work/`) for
removal; the OpenCode image itself is yours to `podman rmi`.

A session's harness follows its model's credential whatever `[harness] id` says:
an Anthropic credential runs on Claude Code, every other provider on
`tracon-agent`. The setting only breaks the tie for a model the node cannot
classify.

`tracon setup` removes what omp left in node-owned state and prints each thing
it removed — today that is `harness-state/agent/`, its login credential
database and the provider document it persisted. It does **not** touch
`credentials.sealed`: the tokens the node holds are provider credentials, they
still work, and the harness they were obtained through is irrelevant to them.
Nor does it touch workspaces or `node.db`.

`tracon session archive-legacy` marks every session of a retired harness
read-only, for good (`--harness` names one). It is deliberately not deletion:

- the row keeps `harness_id` and `harness_version`, so the transcript stays
  interpretable against the thing that produced it;
- transcripts, evidence, candidates and **workspaces are all retained**;
- a session that had not ended is ended, because the process behind it is long
  gone and a row that says `running` for ever is a lie;
- its pending approvals are closed with a visible reason, because nothing can
  answer them;
- nothing can launch it again. The refusal names the way forward rather than
  reading as a session that merely will not start.

To carry one forward:

```sh
tracon session reopen <id> --harness claude    # or native
```

That is a **new session, with a new id**, on the same workspace and branch,
recording where it came from (`parent_session`, `continued_from`). It opens
with an explicit handoff note, because the new harness inherits the workspace
and nothing else — not the old conversation, not its plan, not what it had
already tried. The archived session stays readable at its own id; ask the new
session to read from it rather than assuming it can.

`--harness` may name either supported harness the session's model can run on:
`tracon setup` builds an image for each, and a session runs the one it names
whatever `[harness] id` says. A session on an Anthropic credential reopens on
Claude Code only, and one on any other provider on `native` only.

The new session runs the archived one's model; `--model provider/model` names
another, and the pairing is checked as a session start checks it. A model the
channel no longer offers is refused by name rather than swapped for the node's
default, so pass `--model` to carry the work onto one it does.

## SQL

The node runs no SQL. The database tools are the `sql-review` plugin's
(`tracon plugin add cosmicspork/sql-review`), offered as `sql-review__query`
and `sql-review__describe`.

**For SQL, the database's read-only account is the boundary**, not a parser in
the node or in the plugin. `sql-review` classifies a statement as a read or a
write to decide what to do with it, and a misclassified statement still runs on
the account it was given. So a credential bound as `sql-read` or
`sql-read-<profile>` must be an account the database itself refuses writes
from. Binding one that can write removes the only control there is.

The shipped agreements name the plugin's reads from policy bundle version 25. A
node still on an older signed bundle asks for every `sql-review__query` until you
sign and install the new one (`tracon policy sign`, then restart).

With the plugin not installed, broken, or the node down, SQL follows step 2
above: run `sql-review --read-only` directly, with the read account from its own
`.env` or the environment. It is the same program, outside the boundary, and the
read-only account is still the boundary.

## An approval failed as stale

A plugin tool's approval that ends `failed` with a reason beginning `stale:` is
expected after a concurrent edit: the plugin found that what the card's preview
showed (an issue, a set of rows) had moved before the approved call ran, and sent
nothing. Nothing needs recovering. The agent sees `stale: true` from
`approval_status` and calls the tool again, which raises a fresh card against the
target as it is now.

## Jira

The node does not talk to Jira. The tracker tools are the `jira-review` plugin's
(`tracon plugin add cosmicspork/jira-review`), offered as `jira-review__search`,
`jira-review__issue`, `jira-review__transitions`, `jira-review__comment`,
`jira-review__update`, `jira-review__create`, `jira-review__link` and
`jira-review__transition`, and lent the channel's `jira` (or `jira-<profile>`)
credential: `JIRA_URL`, `JIRA_EMAIL`, `JIRA_TOKEN`; or `JIRA_PAT` for Data Center.

- **Grants.** A `ticket_transition` grant is still listed and matches nothing.
  `jira-review__transition` is consequential: each call is asked, and runs unattended
  only under a `plugin_call` grant naming that exact call, whose target its card
  shows. A new grant cannot be made for `ticket_transition`.
- **The policy bundle.** The shipped agreements name the plugin's reads from
  version 26. A node still on an older signed bundle asks for every
  `jira-review__search` until you sign and install the new one (`tracon policy
  sign`, then restart), or add `[[plugin]] name = "jira-review"` with `allow =
  ["search", "issue", "transitions"]` to `node.toml` meanwhile.

With the plugin not installed, broken, or the node down, run `jira-review` directly:
its CLI reads and proposes changes with its own credential from the environment, a
`.env` or the keyring, and `jira-review mcp` serves any MCP client, holding each write
until you approve it with `jira-review review`.

## Locked out of admin from afar

Admin actions made from off the node need a passkey; made at the node they need
nothing. The node's own machine is therefore the recovery root, and on
Kubernetes "at the node" is a port-forward to the pod, which reaches the node
from `127.0.0.1` with no forwarding header:

```sh
kubectl -n <namespace> port-forward deploy/tracon-node 7420:7420
TRACON_URL=http://127.0.0.1:7420 tracon auth sessions   # or open http://localhost:7420
```

Bind the forward to loopback only (the default). `--address 0.0.0.0` would make
every caller who can reach that port the operator.

**Lost every passkey** (the phone is gone and none was synced):

1. At the node, list them: `curl -s http://127.0.0.1:7420/api/passkeys`.
2. Remove each one, at the node:
   `curl -s -X DELETE http://127.0.0.1:7420/api/passkeys/<id>`.
3. Pair again: `tracon auth issue --public-url https://<public origin>` and scan the QR
   within 15 minutes. With none enrolled, the freshly paired browser may add the
   first passkey without one.

Issuing a new token signs every browser out but keeps the passkeys, so it is the
right move after a phone is lost and the wrong one for a forgotten passkey: it
never reopens the enrollment window while any passkey is enrolled.

**A phone was lost but the passkey is synced elsewhere.** Rotate the token (at the
node, or from another signed-in device with the passkey), then remove the lost
device's passkey if it was not synced. Sign-ins and passkeys are separate:
revoking one does not revoke the other.

**`step_up_unavailable` with `no_public_origin`.** `[auth] public_origin` is
unset or did not load, so the node does not know which origin its passkeys
belong to and refuses rather than guess. Set it (at the node) and restart.
Device approval (the desktop app's way in to a remote node) needs it too.

**A remote edit broke the way back in.** Every `node.toml` key can be edited from
afar with a passkey, including the ones that decide how you reach the node:
`[auth] public_origin` (your passkeys belong to the old origin, so after a
restart none of them answers), `[auth] trusted_proxies`, or a listener address.
Each edit is in the audit log with its keys and values (`config_audit`, and the
push your devices got), so undo it at the node: through the port-forward above,
`curl -s http://127.0.0.1:7420/api/config | jq .hash` gives the version, and a
`PATCH /api/config` with `{"expected_hash": ..., "ops": [...]}` from there needs
no passkey; or edit `node.toml` by hand and restart.

Some keys are only ever changed at the node, and an edit from elsewhere is refused
with that reason: `runtime.kubernetes.state_mount` (not even by an edit there; change
it in the file), and `gateway.harness_listen`, `sandbox.base_image`, `sandbox.bundle`
and `sandbox.release_url` (an edit through the port-forward, or by hand). A remote save that lists more sensitive keys than one
prompt can show is refused with "split it into smaller edits".

**A window was signed in that you did not approve** (a push says "Signed in from
another window"). Someone approved a device request with a passkey, or talked
you into it. At the node, `tracon auth sessions` lists the sessions; the one
marked `approved by <id>` is it, and `<id>` is the session that approved it. Rotate the token (`tracon auth issue`), which
signs out every browser and revokes every device request not yet collected,
then pair again. If the approving session's ID is not one of yours, its
passkey is compromised too: remove that passkey at the node.

**No browser can approve the desktop app.** With no passkey enrolled, only the
node can approve a device request. At the node, open the approval link from the
app with its host changed (`http://localhost:7420/#approve=<id>`), or approve
it with the code the app shows:
`curl -s -X POST -H 'content-type: application/json' -d '{"user_code":"BCDF-GHJK"}' http://127.0.0.1:7420/api/auth/device/approvals/<id>/approve`.

**Home is unreachable** (a mesh with a home: #1298). A cookie a node already gave
keeps working, on that node, until it expires or home's next hello says its home
session ended. A new sign-in or an admin confirmation that needs home is refused,
saying home is unreachable (`step_up_unavailable` with `home_unreachable`). Each
node's own machine is still the recovery root: at the node, through the
port-forward above, nothing is asked. A node that kept passkeys of its own from
before home confirms with them as before. To stop relying on home for a while,
add a passkey on that node from its own sign-in (`tracon auth issue --public-url`).

**A session home signed in elsewhere must go now.** Sign it out at home, or
rotate home's token: home's next hello names only its live sessions, and every
node ends the sessions home vouched for from one that ended (`tracon auth
sessions` on a node shows them as `home:<id>`). To end one on a single node at
once, rotate that node's token.

**Moving home.** Passkeys belong to home's origin, so a new home needs them added
again: pair at the new home and add one there. The old home's passkeys, and any a
node kept of its own, keep working on their own node until you remove them.

## A node whose runtime moved to its own table

A runtime is a `[runtime.<name>]` table now, and nothing is chosen from the host. A
`node.toml` from an older release (one that sets `[runtime] kind`, `local_sessions`,
`harness_memory` or `approved_images`, `[placement] local_limit`, `[boundary] podman` or
`gateway_container`, or has no `[runtime]` at all) is rewritten when the node first loads
it on this release, as text with its comments kept, and the original is kept beside it as
`node.toml.pre-drivers` (written once, never overwritten). Each change is a warning in the
log, starting `node.toml declared its runtime the old way`. A node that named no runtime is
given the one it ran: `[runtime.apple]` on a Mac, `[runtime.podman]` elsewhere. A runtime's
table the node did not run is commented out at the end of the file, never deleted.

- **The node now runs no sandboxes, or the wrong runtime.** Its row in Settings › Nodes
  says `no runtime: this node runs no sandboxes`, or names a runtime this machine does
  not run. Compare `node.toml` with `node.toml.pre-drivers`, declare the runtime it should
  run as one `[runtime.<name>]` table, and restart.
- **The node refuses to load, naming a key it no longer reads.** The file holds both
  shapes, so it was not rewritten: move each key the message names to where it says,
  or delete it, and start again. Starting over from the older file also works:
  `mv node.toml.pre-drivers node.toml`, then start, and it is rewritten.
- **The file is replaced at every start** (a ConfigMap mounted read-only, or a seed
  copied over it each boot). A file the node cannot write is read as rewritten at every
  start, with a warning saying so; one copied over a writable file is rewritten again
  each time. Either way, write the seed in the new shape.

## A node that refuses `client` under a placement entry

`client = true` under `[placement.channel.<name>]` or `[[placement.repo]]` was shorthand
for a `require` table, and the node now refuses to load a file that sets it, true or
false, naming each entry. It is not ignored, because ignoring `true` would let that work
run somewhere the operator had ruled out. Replace each `client = true` with the entry's
own table, and delete each `client = false`:

```toml
[[placement.repo]]
path = "github.com/acme/site"
[placement.repo.require]
route = ["node-only"]
dns = ["none", "node"]
```

A channel's is `[placement.channel.<name>.require]` with the same two keys.

## A node.toml that keeps the node from starting

`node.toml` can be edited from elsewhere now (Settings on another device, the CLI),
and a restart applies whatever it says. So the node keeps a way back:

- `serve` takes an exclusive lock on the state directory, and one beside `node.toml`
  (`node.toml.serve.lock`), first. A second `serve` on either (by mistake, a supervisor
  racing a manual run, a scratch node pointed at the real config directory) stops with
  "another node owns this ..." and counts as nothing.
- Each start is counted in `boot-attempts.json` in the state directory, against the
  file's hash, before the file is loaded. Serving for 30 seconds, or a clean stop,
  clears the count, so only a start that dies before it is serving counts as failed.
- Once a node has run for five minutes, the file it started from is copied to
  `node.toml.last-good`, beside it and with its permissions. Every five minutes after,
  the file as it is then is kept instead, when it loads, has not changed since the
  previous look, and differs from what the node runs only in keys that apply live.
- A start that finds three failed starts in a row of one file restores last-good only
  if last-good itself loads and the file is to blame: it does not load, or a key that
  waits for a restart differs from last-good's. The failed file is moved aside as `node.toml.failed-<ms>` (the
  time of the restore, in milliseconds; next to the real file when `node.toml` is a
  symlink) and last-good is put in its place. The node starts on it, records a
  `config_audit` row with the actor `last-known-good restore`, and pushes
  "node.toml restored" to the operator's devices.

It never loops and never discards the operator's file: a file equal to last-good is
never replaced however often it fails, and the replaced file is always kept first.
A file that differs from last-good only in live keys is never blamed for a failed
start.

**To undo a restore** once the cause is fixed, put the failed file back and restart:

```sh
cd ~/.config/tracon          # or the volume's config directory in a pod
cp node.toml node.toml.restored
mv node.toml.failed-<ms> node.toml
```

then restart the node (Settings › Nodes › Restart, `tracon service restart`, or let the pod restart).
If it fails three more times it is restored again, with a new `node.toml.failed-<ms>`.

**To stop it from restoring at all**, delete `node.toml.last-good`; with no last-good
file nothing is put back. Deleting `boot-attempts.json` starts the count again.

## Recovering the node itself

Everything a node is lives in two directories. On Linux that is
`~/.config/tracon/` for `node.toml` and `~/.local/state/tracon/` for the rest;
on macOS both are `~/Library/Application Support/tracon/`.

| | | |
|---|---|---|
| `node.toml` | the configuration | back it up; hand-writable |
| `node.toml.last-good`, `node.toml.failed-<ms>` | the last file the node ran well on, and any it put aside (below) | kept beside `node.toml`; safe to delete |
| `node-identity.seed` | the node's identity, 32 bytes of hex | **back it up first** |
| `credentials.sealed` | the broker | sealed under a key derived from the seed — worthless without it |
| `node.db` | sessions, corpus, ledger, channel keys, candidates and evidence | back it up |
| `policy.toml`, `policy.toml.sig`, `policy-key.pub` | the signed bundle the node reads at startup | back it up |
| `policy-key.rotations` | the operator key's rotations this node made or took | back it up with the bundle |
| `policy-key` | the operator key's private half, if this node holds it | back it up, separately; see [The operator key](#the-operator-key) |
| `providers/` | harness provider logins | re-doable by logging in again |
| `plugins/data/` | each installed plugin's own data, by channel (`<name>/<channel>/`, 0700) | back it up |
| `plugins/logs/` | plugin processes' output, rotated | disposable |
| `plugins/run/` | one record per running plugin process, so a node killed outright ends them at its next start | disposable; skip |
| `plugins/bin/` | installed plugin builds, pinned by digest in `node.db` | derived from the releases; a lost or changed build is refused by its digest, and `tracon plugin rm` then `add` installs the latest release again, on a new card |
| `local-runtime/`, `workspaces/`, `harness-state/`, `git-home/` | runtime volumes, snapshots, caches | derived; large; skip |
| the vector index, inside `node.db` | semantic search | derived; `tracon doc reindex` |

A node killed outright (SIGKILL, the OOM killer) cannot stop its plugin processes. Each
runs in its own process group, so it outlives the node. At its next start the node ends
every process its last run recorded under `plugins/run/`, but only when the process
holding that pid still started when the record says and runs the same program. A pid
the system has since handed to something else is left alone.

Plugin processes' sockets are in the runtime directory (`$XDG_RUNTIME_DIR/tracon/p/`,
or `/tmp/tracon-<uid>/tracon/p/`), not the state directory, and are made afresh at
each start: there is nothing there to back up. A credential lent to a plugin lives
only in the call that carried it; nothing about a plugin holds one to restore.

A plugin whose `tracon plugin ls` (or Settings › Nodes › Plugins) says *its tools disagree with
its manifest* lists tools its release does not declare, or misses one it does. It
offers nothing and is not started again for that build. `tracon plugin update` or
`rollback` to a build that agrees, or `tracon plugin restart <name> --channel <c>` to
try the same build again once its data is fixed. A plugin that refuses every call at
check 4 (the signature) after the node's identity was regenerated still holds the old
`TRACON_NODE_KEY` from its start: `tracon plugin restart` gives it the new one.

**A fresh node needs, at minimum, `node-identity.seed` and `node.db`.** The
seed is the node's name on the mesh and the key its credentials are sealed
under; the database holds the channel keys without which a meshed node refuses
to start a session on a channel. Restore both, put `node.toml` back, and
`tracon service install` brings the node up as itself.

Without the seed, recovery is re-enrollment rather than restore: generate a new
identity, `tracon enroll` against the hub with a fresh invitation, and have the
channels shared to the new node id. Credentials must be imported again —
`credentials.sealed` cannot be opened by a different identity, by design. The
corpus comes back on its own once the channel keys are there: every node keeps
a replica, so documents, memories, and the ledger re-replicate from the hub.
Sessions, candidates, and evidence do not — they are node-local, and `node.db`
is the only copy.

The mesh's home keeps the hub's frames, members and claims under `home/` in the same
state directory, so its backup covers the hub too: restore that directory with the rest
and members carry on where they were.

## The operator key

The policy key is the operator key: every node pins its public half and accepts policy
signed by it, and any node holding the private half (`policy-key` in the state
directory) can sign and roll out policy. `tracon operator key status` shows its
fingerprint and which nodes hold it.

- **Holding it on more than one node.** At a node that holds it, run
  `tracon operator key share --to <node>`. It shows the receiving node's name and
  fingerprint; compare the fingerprint with what `tracon mesh id` prints on that node
  before answering. The key goes sealed to that node alone, and it keeps it only if it
  is the key it already pins.
- **Where to keep it.** The expected shape is the always-on node holding it, with a
  copy on a machine you own and can reach without the mesh. That puts the key on rented
  infrastructure by choice. Whoever takes that node can sign policy every node accepts,
  which means allowing anything an agent asks; treat a compromised holder as a reason to
  rotate.
- **Taking it off a node.** `tracon operator key drop` on that node removes the private
  half. The node keeps verifying policy; it can no longer sign it. Dropping it from the
  last holder leaves nothing able to sign policy, and the command says so first.
- **Backing it up.** Copy `policy-key` somewhere safe and offline, apart from the rest
  of the state directory. Restoring it to a node whose `policy-key.pub` matches makes
  that node a holder again.
- **Rotating it.** `tracon operator key rotate` at a holder makes a new key, signs a
  record of the change with both keys, and sends it with the current policy to every
  member, which moves its pin. A member that is offline takes it when it is back. The
  other holders' copies of the old key are deleted when they take it, so share the new
  key with them again, and back it up again. Rotate after a holder is lost or taken:
  the old key can still sign a rotation of its own, so do it before whoever has it
  does, from a node you still trust.
- **A node that pins no key.** A node enrolled before any policy existed has no pin
  and refuses every bundle. At a holder, `tracon operator key offer --to <node>`; then,
  at that node, `tracon operator key accept`, which shows the offered key's
  fingerprint to compare with `tracon operator key status` on the holder. The offer is
  also a card on that node's Home, pushed to its devices: tick that you compared the
  fingerprint and accept it there with that node's own passkey, from any device signed
  in to it. Confirm at home and another node's word are refused, since both rest on the
  key being offered. Another node shows the card and can only reject it. No
  re-enrollment needed. A node that already pins a key is only ever moved by a
  rotation.
- **Lost everywhere.** Nodes keep running the policy they hold, and every unmatched
  action is still asked. Without the key nothing can sign a rotation, so to sign
  again a new key has to be pinned on each node, which means `tracon policy keygen
  --force` on one node and re-enrolling the others.

## Reading an archive with nothing running

A session's export is a plain JSON package, and it stays readable without a
node, a database, or a harness:

```sh
tracon session show package.json            # a summary, and whether it verifies
tracon session show package.json --jsonl    # one tagged JSON record per line
```

The JSONL stream is the whole package: a `package` manifest line, the
`candidate` and its `evidence`, the handoff `note`, one line per carried
`document` and `memory`, and one per `file` with its size and SHA-256. Every
line names its own `kind`, so `grep` and `jq` are sufficient tools. A package
that does not verify still renders — it says so on the manifest line rather
than refusing to open, because an archive that will not open is not an archive.

The whole node exports the same way, as [data contract v1](reference/data-contract.md):
sessions, events, work items, decisions, drafts, documents, memories, workspace
state, evidence and provenance, one signed JSONL file with credentials and keys
left out (transcripts are kept, and can carry anything a session saw):

```sh
tracon data export -o node.jsonl              # from the running node (or Settings → Nodes)
tracon data show node.jsonl                   # counts per kind, and whether it verifies
tracon data show node.jsonl --jsonl           # every record
tracon data show node.jsonl --documents docs/ # the documents, as document export writes them
```

Version 1 is export only. A verified export says the file is whole and which node
wrote it; it grants nothing, and reading one changes nothing anywhere.

## Rebuilding the vectors

The vector index is derived data. It is node-local, it never replicates, and it
is reconstructible from the documents and memories the node holds, so it is
never part of a backup:

```sh
tracon doc reindex
```

That drops the index and builds it again from the corpus, reporting what it
embedded. The background sweep fills in what is missing or stale per record, a
different `model` in `[embed]` included. It cannot repair an index that is present
but wrong: a half-written file, or another model served under the same name. This
can.
A node with `[embed]` off has no index and says so; retrieval there is FTS-only
and complete without it.
