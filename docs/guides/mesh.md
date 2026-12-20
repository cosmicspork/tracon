# More nodes

![Nodes: this machine, its peers, their providers and credentials](../media/nodes-desktop.png)

Nodes see each other through the hub — an always-on relay that routes sealed frames
and can read none of them. A hub outage costs latency, never work: local sessions
continue and queued items deliver when it returns. A peer shows as reachable while
the hub sees it connected; the hub tells every node the moment one comes or goes,
so nodes do not announce themselves on a timer.

The hub can be a node: the always-on one, with `[mesh] home = true`, serves the hub's
routes on a listener of its own and needs no separate deployment.

```sh
# the first node, always-on, as the mesh's home: in its node.toml
#   [mesh]
#   home = true
#   home_listen = "0.0.0.0:7430"
#   home_url = "https://mesh.example.org"     # what invitations name
# then restart it (or run `tracon mesh init --home`, which sets home), and
tracon channel create personal
```

Every other node points `hub_url` at the home listener's public address (`home_url`,
which this node's invitations name) and works as it would with a separate hub. Sessions still start and run while home is unreachable; frames
wait in each node's outbox.

A mesh that runs on a standalone hub moves to a home node with `tracon mesh move-home`,
run at the node that will be home (with `[mesh] home = true`, restarted, and holding the
operator key) while it still dials the old hub:

```sh
tracon mesh move-home --to https://mesh.example.org
```

It runs only there: the route takes the node's own machine and the operator token, and
`--node` is refused, since the move hands the hub to the node that runs it. For a node in a
container or pod, run the CLI inside it (`kubectl exec -it <pod> -- tracon mesh move-home
--to https://mesh.example.org`, or `podman exec`), with `TRACON_TOKEN` set to that node's
operator token. Without a CLI in reach, port-forward to its operator port (`kubectl
port-forward <pod> 7420`) and `POST /api/admin/mesh/move-home` with `{"to": "<url>"}` and
`Authorization: Bearer <that node's operator token>`.

The operator key signs a notice naming the new address. The old hub records it and from
then on takes no writes: it still answers reads, and every answer carries the notice. Its
members and every channel's frames are copied to home at the sequence numbers they had,
so every member's place in each channel still holds, and home dials its own listener.
Each member follows the notice on its next contact with the old hub, writing the new
`hub_url` into its `node.toml`, but only when the operator key it pins signed it; a
member that pins none stays, and says so. Frames a member queued meanwhile wait and go
to home. Keep the old hub running until every member has moved, offline ones included:
one that comes back after the old hub is gone needs `hub_url` set by hand.

The standalone `tracon-hub` still works, for this release; it will then be retired in
favour of a home node:

```sh
# the hub, once, somewhere always-on (also ghcr.io/cosmicspork/tracon-hub)
TRACON_HUB_ADMIT=<first node id> TRACON_HUB_DATA_DIR=/var/lib/tracon-hub tracon-hub

# the first node
tracon mesh id                                # for TRACON_HUB_ADMIT
tracon mesh init --hub https://hub.example.com
tracon channel create personal
```

To enroll another machine, open **Settings → Everywhere** (or use `tracon mesh invite`).
Choose the existing channels to share and create an invitation. It includes a QR,
code, and this line for the new machine:

```sh
curl -fsSL https://raw.githubusercontent.com/cosmicspork/tracon/main/install.sh | TRACON_ENROLL='<invitation url>' sh
```

That installs, enrolls (you confirm the fingerprints match — from the phone if that
is where you are), sets up the boundary, and installs the service. Paste it into a
cloud console's user-data and a fresh VM comes up enrolled.

**Compare both fingerprints before admission.** Each side prints its own and the
other's: the inviter shows the new node's, and `tracon enroll` shows the inviting
node's, which is the only node it takes keys from while enrolling. Enrollment hands
the new member the selected channel keys and signed policy, not the private signing
key. Logging
a browser into an existing node does not enroll another machine or grant it keys.

**A reachable node can be configured remotely, with the operator's word.** Any member
of the mesh reads another node's settings; a change runs only with an assertion signed
by the operator key the node pins (`tracon operator key share` gives the key to a node;
the mesh's home holds it). From a node that holds the key, **Settings → Nodes › Providers**
signs another node's providers in and out, and **Settings → Configuration → A peer's
node.toml** reads and edits its configuration. Each change is confirmed with your
passkey on the node you are using (or at its machine), with a prompt naming the peer
and the start of its id, and the peer checks the key's signature, that it is for
exactly that change on exactly that node, and that it was not used before. On a node
that does not hold the key, the prompt sends you to the mesh's home to confirm there.
The same goes for the peer's admin cards in your queue: allowing its repository setup
proposal, Dockerfile trial or plugin install or update card, or saving an egress host
for its repository or a fetch pattern to a channel's allow list, asks for the
operator's word with a prompt naming the peer and what the answer does there (and
which arguments you edited). Without it, the peer refuses the answer and says why; an
admin answer also needs both nodes to be members of the card's channel. Refusing a
card, or any other answer, needs only that the answering node is a member of the
mesh. With the operator's word, any key a remote edit may change can be changed from
another node, `[auth]`, `[mesh]` and where credentials go included; only the host-only
keys (listeners, paths, the images the node runs) stay with the node's own machine. The
same goes for the node's other routes: any of them runs from another node's Settings
with the operator's word, except the browser's own sign-in and passkey routes. The
`[mesh] admin_peers` list earlier builds read is gone, and a node ignores it.

The same node picker appears where a node's other admin actions live, so a node you
administer is run from yours: **Settings → Nodes › Plugins** (check for an update, roll back,
restart a plugin on a channel), **Settings → Everywhere › Signed policy** (make and revoke
authority grants), **Settings → Channels** (stop or reopen a peer's channel to external
harnesses, turn its pushes on or off), and **Settings → Nodes → Restart** (now, or when its sessions
finish). Each is one passkey prompt on your node naming the peer and the action, and
the peer runs it through its own route and pushes it to you as done by your node.
Installing or removing a plugin, the operator token and passkeys, the mesh's members,
credentials, policy signing and the service stay with the node itself.
Provider login stays on the selected node; credential listings show names and
bindings, never secret values. Sessions can be started, prompted, reviewed, and
stopped from another channel member.

Mesh invitations, admission, removal, and explicit hub channel sharing require
administrator authentication, including on loopback, and work from an authenticated
remote browser. **Maintenance** service changes additionally require local access,
the fixed supported supervisor, and no active sessions. A scheduled restart is not
a completed restart; unsupported or ambiguous service identities are refused. The
restart that applies a `node.toml` change (see [Configuration](../reference/configuration.md#configuration)) drains
active sessions instead of refusing them.

**Permissions & policies** separates verified installed files from the running
process policy. On a managing node, initialize a missing policy. When the build ships
a newer policy than the one installed, the card says so with its rule changes, and
**Preview** shows it as a diff against the installed bundle (the **Edit** tab is the
whole file, and an edit there updates the diff). Nothing is signed until **Sign &
install**, which signs exactly the text shown and installs it on that node in one
request: one passkey from a remote browser, none at the node. It is refused if the
installed bundle changed since the preview opened. It never rotates trust keys or
overwrites a partial/custom installation during initialization. The card then lists
every node with the policy it last said it runs; **Diff** on a node behind reads its
bundle through it, and **Push** sends the installed bundle to every node behind. Push
asks for no passkey, since the bundle is already signed and each receiver verifies
the signature before installing. A node stays unconfirmed until it returns a matching
authenticated installation receipt; retry resends the stored bundle rather than
silently resigning it. Legacy or missing compatibility metadata is unknown, not
success.

**Channels** are the isolation: a channel is a key, a node that was not handed the
key cannot read that channel's work, and a meshed node refuses to start a session on
a channel it holds no key for. Credentials bind to channels (and optionally to
nodes), so the work channel's Jira token exists only where work happens. Whether a
channel notifies your phone is a binding too:

```sh
tracon channel bind work notify.enabled=false   # the desktop tray is enough for work
```

Once the nodes pin the operator key, a channel's shared bindings (budgets, phase
models, review and publish settings, whether it is archived, and the rest) are a record
signed by that key, like a repository's setup: the node that holds the key signs the
bindings it holds for each channel the first time it finds none, and each change made
there afterwards is a newer record that every node of the channel applies, ordered by
when it was signed rather than by when it arrived. A node that does not hold the key
refuses a change to them; make it on one that does. The bindings each node keeps for
itself, `notify`, `external_stopped` and `external_paused`, stay that node's, and a
key handoff no longer carries bindings for a channel with a record. The channel's
launch manifest (each skill, instruction and agent) and its grants that hold for the
whole channel, the fetch allow list among them, are records the same way: signed where
the key is, applied on every node of the channel, and refused as a change on a node
without the key. An address allowed from an approval card there is saved for that
session alone. A grant for one session is always its node's. The data export carries
the records (`setting_record`).

Those items and grants were each node's own before, so nodes may hold them differently.
A node without the key sends the nodes that hold it each item or grant it has that no
record says, and each that the channel's first record replaced there with something
else. One that nothing disagrees with is signed as the channel's. The rest wait in
**Settings → Channels**, under **Channel settings waiting for you**, on a node that
holds the key, beside what the channel holds now: **Keep** on one signs it as the
channel's, the same on every node, and the others stop waiting. Two nodes' items never
replace each other silently. Each one waiting is also a card on Home on the nodes that
hold the key, with the same choices, pushed once when it first waits and again when a
node's version changes.

**Moving or forking a session.** A session screen's **Move or fork** panel sends work
to another node of the channel, or forks it here.

- **Move:** the work carries on elsewhere and this session closes. The export is a
  signed package, bound to the candidate's identity so a receiver cannot be handed
  unrelated bytes under its name. It carries the candidate's commit tree with its
  branch history, its check and review evidence, and any documents or memories you
  select. Over the mesh it is queued to one node, whole when it fits one frame and
  otherwise in pieces. The outbox is durable, so a delivery cut off by a restart
  carries on, and a receiver missing pieces is sent just those again. The receiver
  recreates the branch with its commits on its own clone of the origin, in a fresh
  runtime-owned workspace (never a bind mount). Its new session takes over the work
  item, project and what was left of its budget (a spent source needs a budget named
  on import), keeps what started the source, links back to the source, and opens with
  your note and the source's last state. Once the receiver confirms the import, the source closes,
  naming the session that carries the work on. Only the destination may confirm, and
  a repeated confirmation changes nothing.
- **Fork:** a new session from this one's branch and context, here or on another
  node, while this one keeps running with its own task, reviews and branch. The fork
  gets its own branch (this one's with `-fork` unless you rename it), workspace,
  budget and model, and opens knowing it is a fork at the source's head commit, with
  your note. Only committed work goes with it. Each session names the other. A fork
  is made where the session runs; an external session and a review session cannot be
  forked. From the command line: `tracon session fork <id> [--to <node>] [--branch]
  [--note] [--model] [--budget] [--task | --new-task] [--send-transcript]`.

Either way the new session is handed what the source left, read-only, at
`~/handoff/<source-id>/`, as a continuation on one node is, and its scratchpad is
copied into the new one's. On one node that is everything. Across nodes the package
(version 3) carries only what may leave a node: `brief.md` (prompts, messages,
questions and answers, reviews, without tool output, at most 256 KiB), the scratchpad
(at most 4 MiB and 1,000 files), the prompts and the work item, all with
secret-looking lines redacted, in at most 8 MiB. The source's whole log
(`conversation.md`) and its harness's record (`transcript/`) stay on its node, and the
new session is told so, unless you tick **Send the full transcript** (`send_transcript`
on the API, `--send-transcript` for a fork). They then go too, under the same caps and
redaction. `handoff.json` lists what came, and what was left on the source and why. A
node that reads no version 3 package (an older release) is sent the version 2 package
it always was, without the bundle; a downloaded package is version 3, which an older
release refuses as an unsupported version.

A move or handoff that arrives on another node waits there for you to import it, and
so does a fork that could not start by itself. Each is a card on Home, on that node
and on any peer that shows its channel, pushed once to that node's devices: **Import**
does what the Import panel does with its defaults, and opens the panel instead when
they cannot do (a moved session that spent its budget needs one named). **Dismiss**
takes the card away and leaves the package in Sessions → Import.

A package can also be delivered as a file, with no mesh. Each package is imported
once, and a repeated import reuses the workspace it made rather than leaking another.
The hub can also roll up a channel's session and queue counts for nodes it has been
explicitly handed that channel's key for. That is opt-in per channel, and revoked the
moment the hub loses the key.

## One sign-in at home

Sign in once, at the mesh's home, and home signs you in on any other node. A browser
with no session on a node offers **Sign in at home**. If you are not signed in at home
yet, you sign in there first. Home then shows one button that takes you back to that
node with home's word, signed by the operator key, and the node gives your browser its
own session. Home's word names that node alone, lasts two minutes, and works once. The
node checks it against the operator key it pins, so it needs no token or passkey of its
own. A node it vouched for keeps that session for up to 30 days, as for a device
approval.

For this, home needs the operator key and `[mesh] home = true`, and every node needs
`[auth] public_origin`, which it names in its hello so home knows where to send you
back. A node's own token and device approval still work, and on a node's own machine
you need nothing.

An admin action on a node (anything that asks for a passkey there) can be confirmed at
home in the same way. The confirmation offers **Confirm at home**, and it is the only way
when the node has no passkey of its own. It opens home in a window of its own. Home shows
what the node says it is asking, you confirm with a passkey you enrolled at home, and
home's window hands its word back to the node's window, and to no other origin. The node
takes it only for exactly the request it asked about, once, within two minutes. What home
confirms is the node's account of the request: confirm only what you just asked for there.
The browser must allow that window to open.

A device approval (**Sign in from another browser**) works the same way. The browser
that approves can sign in on the node through home, and the node's passkey prompt for
the approval is confirmed at home. The window that asked gets a session on that node.

A session home gave on another node ends with the home session it came from. Home's
hello names its live sessions, so after you sign out at home, or rotate home's token,
every node ends the sessions it took from home's word within one heartbeat. Settings →
Passkeys says which kind each passkey is. At home they confirm on every node. On
another node, any passkey it kept from before is "this node only", and works there until
you remove it.

If a node cannot reach home, a session it already gave keeps working. A new sign-in at
home, or a confirmation that only home can give, is refused with a message saying that
home is unreachable. The node's own machine still needs nothing.

## Channels a node does not hold

A node holds the channels it was handed: it stores their credentials, provider
sign-ins, repository records, clones, documents, memories and session workspaces, and
runs their sessions. Every node in the mesh still shows what waits on you in every
channel, held or not: each session's record (its task and state), its
approval cards and questions, and its reviews and reports. You answer a card, decide a
review or reply on it from any node, and the answer goes to the node that owns it.

So a node that does not hold a channel does store some of it: the session rows, the
card and question text, and the content of each review you open there, its diff
included. It stores no transcript, credential, sign-in, repository record, clone,
document or memory of the channel, and it starts, forks, moves and schedules no session
on it: it refuses, saying it does not hold the channel, and the composer does not offer
it for that channel. **Settings → Everywhere** lists, for each node, the channels it holds and
the ones it only shows.

An answer given on any node goes to the node that owns the card; one that is away takes
it when it returns, and the card stays waiting there until then. A node pushes to the
devices paired with it for every channel it shows, held or not, and a channel whose
pushes are turned off is silent on every node: its owners say so beside its cards.

## Who is in the mesh

The hub's member list says who the hub routes frames for, and a mesh does not take the
hub's word for that. Once a node in a mesh pins the operator key, the mesh has a node
list signed by that key: the first node that holds the key signs the members it knows,
admitting a node there (an invitation, `tracon mesh admit`) signs a list that adds it,
and removing one (**Settings → Everywhere**, `tracon mesh remove`) signs a list without it,
before the hub is asked. A node without the key refuses to admit or remove anyone and
says where to do it. Every node keeps the newest list the operator key signed, and takes
no frame from a node it does not name and hands such a node no channel: its frames are
held until a list names it, or dropped when the hub's retention runs out. **Settings →
Mesh** marks a member the hub lists but the node list does not, and a node that holds the
key can add it there.

## Repository setups a channel owns

A repository's `[[repo]]` entry starts as the node's own. Give it to a channel and it
becomes the setup every node that holds the channel runs that repository with:

```sh
tracon repo share github.com/acme/orbit --channel personal
```

The entry must be named by its forge identity (`path = "github.com/owner/name"`), and the
node must hold the channel and the operator key. The entry leaves `node.toml` and becomes
a record signed by the operator key, which goes to the channel's other nodes at once and
again beside each snapshot, so a node that joins later or was away learns it too. A node
keeps a record only if the operator key it pins signed it and it is newer than the one it
holds; a node that does not hold the channel never receives it. The record carries the
whole entry except the image a node pinned.

On a node in a mesh that pins the operator key, every `[[repo]]` entry named by a forge
identity moves into a record this way on its own. Where the key is held, the node takes
its own entries and those other nodes send it, and signs each repository's that no
other node's entry or record disagrees with, for the channel its latest session there
was on, or the only ordinary channel it holds. A node without the key sends its entries
to the nodes that hold it and drops each once a record settles it. A repository whose
nodes' entries disagree, or whose channel could not be told, waits in **Settings →
Repositories** for you to pick which setup the channel keeps, or to decline a node's
entry, which leaves it out until that node proposes a different one; two tables are never
merged silently. An entry for an absolute path names one checkout and stays the node's own.
Afterwards a `[[repo]]` table for a forge identity is refused by the configuration
editor; set it in Settings or with `tracon repo set` instead.

From then on an edit of that repository, in **Settings → Channels → Repositories**, with `tracon
repo set` or `tracon repo rm`, or from an approved setup proposal, is signed as a new
record and sent to the channel. On a node that does not hold the operator key such an
edit is not signed there: it is sent to the nodes that hold the key, again every hour
until a record settles it, and waits in their **Settings → Channels → Repositories** under
**Waiting for you**. The operator confirms it, which signs it as the channel's record, or
declines it, which signs nothing; a newer change from that node waits again. It is
also a card on Home there, with the same choices, pushed once per change. Until then
the node that made it keeps running the channel's current setup, and its Settings shows
the change as sent for confirmation. A new repository entry for a forge identity made
there is sent the same way, for the channel its sessions use. Outside a mesh, such an
edit is refused. Settings and `tracon repo ls` name the
channel that owns each such entry, and the data export carries the records
(`repo_record`).

When a node keeps a changed record for a repository it has built, it rebuilds what it
built from the old one: the repository's image, then the prepared snapshot its runs start
from. Then it removes the images the old record built, each once no open session started
from it; one a session still uses is tried again every ten minutes. A session already
running keeps its sandbox. A rebuild that fails is not retried on its own; rebuild it
from Settings or with `tracon repo build`. Each node says on the channel how its build of
the current record stands, and **Settings → Channels → Repositories** lists, under each channel's
repository, the nodes where it is built, rebuilding (with the step), failed (with the
step and why), or pending, saying when a pending node is away. A node whose runtime
cannot build images does not rebuild at all, and is listed as not building there.
The data export carries these too (`repo_build`).

## Home on the internet: three hostnames

A home node that members reach over the internet is published under three names, each
behind what suits it:

| Hostname | Points at | In front of it |
|---|---|---|
| `tracon.example.org` (interface) | the node's own listener | an access proxy with a browser login (Cloudflare Access, for one); passkeys confirm admin actions inside it |
| `mesh.example.org` (mesh) | `[mesh] home_listen` | the same proxy, wanting a **service token**: members send it with `[mesh] home_headers`, each value a credential's `TOKEN` (`CF-Access-Client-Id` and `CF-Access-Client-Secret` for Cloudflare). A node's signature is still what authorises it |
| `*.relay.example.org` (relay) | `home_listen`, or `[mesh] home_relay_listen` for raw TLS | **nothing**: a sandbox cannot hold a token. The TLS inside is the sandbox's to its node, pinned to that node's certificate and never terminated at home, with a one-time token only the node checks |

Members set `hub_url = "https://mesh.example.org"` and the same `home_headers`, with
the credentials in their own stores (`tracon credential import`, each with the token as its
`TOKEN`).
The home listener answers only the hub's routes (`/v0/*`, `/health`): asking it for the
interface or `/api` is refused, so publishing it exposes nothing else of the node.

## The hub

`tracon-hub` ships as a static Linux binary and as `ghcr.io/cosmicspork/tracon-hub`,
configured by environment:

| Variable | Default | |
|---|---|---|
| `TRACON_HUB_ADDR` | `127.0.0.1:8080` | listen address (the image sets `0.0.0.0:8080`) |
| `TRACON_HUB_DATA_DIR` | in memory, with a warning | durable frames, members and the replica |
| `TRACON_HUB_ADMIT` | — | node ids, comma-separated, admitted at startup so something can connect |
| `TRACON_HUB_RETAIN_DAYS` | 14 | how long frames are kept |
| `TRACON_HUB_MAX_SKEW_SECS`, `TRACON_HUB_MAX_CHANNEL_BYTES`, `TRACON_HUB_ENROLL_TTL_SECS`, `TRACON_HUB_ENROLL_RATE_PER_MIN` | 300, 256 MiB, 600, 10 | limits |
| `TRACON_HUB_REPLICA` | on when there is a data dir | the hub's own replica of what it can open |
| `TRACON_HUB_PROMOTE_AT` | `03:00` | the hub-side promotion batch |
| `TRACON_HUB_SNAPSHOT_ENDPOINT`, `_BUCKET`, `_ACCESS_KEY`, `_SECRET_KEY`, `_PREFIX`, `_EVERY_HOURS`, `_KEEP`, `_PUBKEY` | off; when on, every 24 hours, 14 kept | encrypted snapshots to S3-compatible storage; `tracon-hub snapshot-key` makes the key |
| `TRACON_HUB_RESTORE_SEED` | — | for `tracon-hub restore` |
| `TRACON_HUB_RELAY_DOMAIN`, `TRACON_HUB_RELAY_MAX_STREAMS` | off; 16 per node | the sandbox relay: TLS the hub does not terminate, routed by its SNI, `<node label>.<domain>`, to a node that serves it over a connection it dialled out. The domain alone turns on `GET /v0/relay/connect`, a WebSocket on the hub's own address that carries that TLS, so it works behind a proxy that terminates TLS and passes WebSockets; the domain then needs no DNS record |
| `TRACON_HUB_RELAY_ADDR` | off | also a raw TLS listener for the relay, for a provider whose egress admits only addresses: publish it on 443 at a public address with a wildcard DNS record for the domain. It cannot sit behind a proxy that terminates TLS. Needs `TRACON_HUB_RELAY_DOMAIN` |
