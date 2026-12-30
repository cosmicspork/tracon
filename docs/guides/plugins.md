# Plugins and other MCP servers

Tools a session is offered beyond the node's own: another MCP server the node
proxies, a provider's command-line tool the node runs, or a plugin the node
installs, supervises and brokers. Writing a plugin
is [the plugin contract](../reference/plugins.md).

## Other MCP servers

An MCP server outside the node (a tracker's, a design tool's) is registered as an
`[[mcp_server]]` under **Settings → Nodes › Configuration** or in `node.toml`: its
streamable HTTP address, the channels it serves, and optionally a broker credential
whose `TOKEN` is sent with each request. Only the node speaks to the server. An
execute session, or a harness you run yourself, sees each of its tools on the node's
own MCP endpoint as `<name>__<tool>`, deferred behind tool search like the node's
other tools. Each call is decided before the node makes it: a signed policy denial
refuses it; the entry's `deny` list refuses it, its `ask` list puts it to you, and
its `allow` list runs it unattended (only while the policy bundle is valid). A tool
no list names is asked, unless a policy rule allows `<name>__<tool>` by name, or the
entry says `trust_read_hints = true` and the server marks the tool read-only, which the
shipped policy then runs unattended. An
asked call is an approval like any other, holding the exact arguments the session
sent, and runs once you allow it. Where the entry says `preview = true`, the card also
shows what the server says the call would do, and Allow waits until it has (the server has
to implement it: [An MCP server's previews](../reference/plugins.md#an-mcp-servers-previews)). A server that cannot be reached is reported to
the caller, not put to you. An agent that comes through a `[remote]` gateway is offered
its tools only where the entry says `remote = true` (see [Remote agents](remote-agents.md)),
which Settings shows on each server. `GET /api/mcp-servers` lists each server, whether it
could be listed, and how a call to each tool is answered now. Only streamable HTTP
is supported; a stdio server is not.

## Provider CLIs

A provider's own command-line tool (`aws`, `gcloud`, `wrangler`) can run on the
node for an agent that never holds its credential: listing a bucket or
invalidating a cache from inside the boundary. Each is a `[[provider_cli]]` in
`node.toml` (see [the configuration reference](../reference/configuration.md)):
the program, the broker credential (kind `env`) whose variables become its
environment, the channels it serves, and the argument prefixes it may run under
the policy. An execute session, or a harness you run yourself, calls
`provider_cli_run` with the tool's name and its arguments as a list; no shell
reads them.

The program is held to the same rules as any program the node runs (`publish.gh`
and the rest): out of an agent's reach, owned and writable by nobody but root or
the node's user, and checked again just before every run. It may not be a shell
or an interpreter, by its name or by where its links lead. It starts with nothing
of the node's environment but a `PATH` the guard trusts, in an empty directory of
its own that is also its `HOME`, so it reads no profile of yours beside the
credential it is lent. An argument carrying a credential's value is refused.

The node, never the agent, puts the credential where the program wants it: in the
environment, in the entry's fixed `args` (`{cred.FIELD}`, put before the agent's
arguments), or in a file under the run's home (`credential_files`, its path as
`{file.FIELD}`), which goes with the run. `allow` says only how the agent's
arguments begin, so anything may follow an allowed prefix: list in `deny_args` every
global option that loads a config, plugin or hook, names a file to write, or changes
the endpoint (for example `-c`, `--config` and `--log-file`). An agent's argument
that passes one is refused before anything is asked, after a `--` too.

A run whose arguments begin with one of the entry's `allow` prefixes, word by
word, is decided like any other tool call: a signed policy rule under the `tool`
kind can allow `provider_cli_run`, scoped with `args` globs on `cli` and on
`command` (the arguments joined by spaces), and a denial's substrings see the
whole line. Without such a rule it is asked. A run under no prefix is always put
to you, with the exact arguments, unless a signed rule denies it.

Every credential value in what it prints is replaced as it is read, and each stream
is written whole (up to `output_max_bytes`) to a file the agent reads with its own
shell: `.tracon/output/<run>/` in a session's workspace, ignored by Git, or
`$XDG_RUNTIME_DIR/tracon/external/<channel>/output/<run>/` for a harness you run
yourself. The result shows the first 32 KiB of each stream, and for a stream that was
cut, the file's path, its bytes, lines and SHA-256. Nothing else is redacted: a secret
the program derives and prints itself (`aws sts get-session-token`, `gh auth token`)
reaches the agent, so leave such commands off `allow` and every run of them is put to
you. Every run is recorded on the session's log, or on the channel's external log for a
harness you run yourself, as `provider_cli_ran`: the fixed and the agent's arguments,
the exit status, where the output went, and the size and SHA-256 of everything each
stream printed.

## Plugins

A plugin is a program, optionally with a static UI, that a repository publishes on
GitHub in a fixed shape, and that the node installs on your approval. These are the
node's own, not the harness plugins a channel's launch manifest installs into a
session. Each GitHub release carries one `<name>-<version>-<target>.tar.gz` per target
(`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`) and a
`checksums.txt` that lists them. An archive holds `tracon-plugin.toml`, `bin/`, and
optionally `ui/`, and nothing else. The manifest (contract 1) gives the plugin's name,
version, the program it runs under `bin/`, the broker credentials it may be lent, the
tools it offers, its UI, the hosts it says it reaches, the document formats it owns, and
the node methods it calls (see "A plugin calling the node" below).
An unknown key is refused.
Writing a plugin is covered in [docs/reference/plugins.md](../reference/plugins.md):
the manifest's fields, the release shape, the process the node starts, the signed caller
context, previews and formats, and testing against a scratch node.

`tracon plugin add owner/repo` fetches the latest release for this node's target and
checks the archive against `checksums.txt`. It refuses an owner outside `[plugins]
owners` (`cosmicspork` by default) before asking GitHub anything. It also refuses an
archive whose entries are not plain files and directories, and a manifest that does not
validate or does not match the archive's name. Then it stages the build under
`<state dir>/plugins/bin/<name>/<version>-<digest>/` and raises an **install card** on
the channel you name with `--channel` (or `[session] default_channel`). The card lists
the tools, the credentials (marking those lent only to a call from an approved card),
the UI, the egress it declares (shown, not enforced) and the formats, and pins the
archive's sha256. Nothing is installed until you allow it. Allowing it is an admin
action, so from off the node's machine a passkey confirms it. Another node can allow it
too, with the operator's word for it: the card shows on every member of its channel,
and allowing it there asks for the operator key's signature (that node's passkey where
it holds the key, or a confirmation at the mesh's home),
with a prompt naming the plugin's node and the start of its id. Before the build becomes
the active one, the node checks it again on disk. `tracon plugin add ./dist/<archive>.tar.gz` stages an archive
you hold, for testing the shipped shape on a scratch node. It is pinned by its own
digest and held to no owner, since you are its source. A plugin that declares a format
another plugin owns is refused, naming the owner. So is one named like an
`[[mcp_server]]`, since their tools share the `<name>__<tool>` names.

`tracon plugin update [name]` raises a card for a newer release, showing what changed in
the manifest and the release's notes, while the installed version stays active.
`tracon plugin rollback <name>` goes back to the version before, which was approved when
it was installed, so no card is raised. `tracon plugin rm <name>` removes its builds and
keeps its data under `<state dir>/plugins/data/<name>/`; `--purge` deletes that too.
Rolling back and removing are admin actions, as is restarting a plugin's process.
Settings › Nodes › Plugins can do the first two as well: each plugin's row has **Check for
update**, which raises the same update card on the channel picked in the card's header,
and **Roll back to `<previous>`**, which asks in the page first. That works from the
PWA on a node you reach through the hub, with a passkey confirming the rollback.
Picking another node in the page's node picker does the same on a peer, restarting a
plugin's process on a channel included: the operator's word confirms it, with a prompt
naming that node, and the peer checks the operator key's signature before it runs it.
Installing and removing stay with `tracon plugin`, at the node.
**In a mesh.** Once the nodes pin the operator key, which plugins run from a release,
and at which release, is the mesh's, the same on every node. On a node that holds the
key, allowing an install or update card, a rollback, and `tracon plugin rm` each sign
the plugin's record: its repository, release tag and version, and the sha256 of the
release's `checksums.txt`, which pins every target's archive at once. The first time
such a node runs a release plugin with no record, it signs one for it. Every other
node follows the record within a few minutes, with no card, since the operator
already allowed it: it fetches that release for its own target, refuses it unless its
`checksums.txt` is the one pinned and the archive matches it, and installs it,
superseding a card waiting there; a record that says removed removes the plugin there,
keeping its data. A node whose `[plugins] owners` does not allow the repository
refuses it and says so, and one that fails tries again an hour on. On a node without
the key, `tracon plugin add`, `update`, `rollback` and `rm` of a release plugin are
refused, naming where to make the change. A plugin installed from a local archive
stays its node's own, and wins over the mesh's release of the same name there.

`tracon plugin ls` lists what is installed, the version before it, any build waiting
on a card, and the channels it is offered on now (with its `[[plugin]] channels`, when
set). It also lists each tool of the active build and how a call to it is answered
now (runs, asked or refused) and by which rule. That answer is the signed policy's on a
channel no rule is scoped to, with the plugin's `[[plugin]]` entry applied. Settings ›
Plugins shows the same.

The node runs a plugin as one process per channel, started when it is first used there:
a call to one of its tools, a card's preview, a request from its page, or a format
conversion. Listing tools does not start it, once the node knows what the active build
lists. It learns that from the build's first start, kept in the node's database across
restarts, so only the first listing after an install, update or rollback starts the
build (on the channel that listed) to find out. A process stops once it has gone unused
for its `[[plugin]]` entry's `idle_timeout_secs` (15 minutes by default). It also stops
when the plugin is updated, rolled back or removed, and when the node shuts down; the
next use starts the version active then. The node checks the build's digest again and
runs its `exec` with `--socket <path> --data <dir>` appended (and `--node-socket <path>`
for a plugin that calls the node). The environment is empty except for
`TRACON_PLUGIN_TOKEN` (fresh for each start and held only in the node's memory),
`TRACON_NODE_KEY` (the node id) and `TRACON_CONTRACT=1`. Credentials are never in it:
they are lent per call. The socket is in a 0700 directory of the node's runtime
directory (`$XDG_RUNTIME_DIR/tracon/p/`, or `/tmp/tracon-<uid>/tracon/p/` where that is
unset), and the plugin's data and working directory is `<state
dir>/plugins/data/<name>/<channel>/`, also 0700. A process is ready once MCP
`initialize` answers on its socket within 30 seconds and its `tools/list` names exactly
the tools its manifest declares. A plugin that lists a tool it does not declare, or
leaves out one it does, is unhealthy at once with the difference as its last error (`its
tools disagree with its manifest: lists x not declared; declares y not listed`), offers
nothing, not even what an earlier start of the build listed, and is not started again
for that build until you restart, update or roll it back. Its tools are offered from what
the build last listed, kept across node restarts, so only the first listing of a build
starts it; a manifest whose every `[[tool]]` declares its `input_schema` is listed from
the manifest itself, and its plugin starts only when a tool is called or its page
opens. A start whose tools describe themselves otherwise than declared is refused the
same way. One that exits or is not ready
is started again after a wait that doubles from 1 second to 60; if it fails again after
the 60-second wait it is marked unhealthy and left down until it is next used or
restarted. Its output is kept in memory and in `<state
dir>/plugins/logs/<name>/<channel>.log`, rotated at 1 MiB with three kept. `tracon
plugin ls` shows each process's state, pid, uptime, restarts and last error, `tracon
plugin logs <name> --channel <c>` its last lines, and `tracon plugin restart <name>
--channel <c>` starts it afresh, or starts it on a channel where it has not run yet.
Settings › Nodes › Plugins shows the same. A `when_idle` node restart waits for running plugin
processes as it waits for turns.

A plugin's tools are offered to execute sessions and external harnesses as
`<plugin>__<tool>`, beside the node's own, on a channel that binds a credential the
manifest declares (by its `name`, or a binding its `pattern` matches), or on every
channel when it declares none. A plugin lent credentials whose every tool is sent to its
owner (`replica` with each tool `"queue"` or `"owner"`) is offered on the channel's other
nodes too, with the credential bound on the owner only: name the owner in Settings ›
Channels › Plugins, bind the credential there, and list the channel in each node's
`[[plugin]] channels`. Its calls are sent to the owner and decided there, so a
consequential one is carded once, on the owner (see
[A plugin lent credentials on one node](../reference/plugins.md#a-plugin-lent-credentials-on-one-node)).
To keep a plugin to the channels you use it on, list them
in its entry's `channels`: it is then offered only there, still only where its
credentials are bound, and `channels = []` offers it nowhere. On any other channel its
tools are not listed, a call is refused naming the setting, its page and card previews
are refused, prose in a format it owns is shown as written, and no process of it is
started. The change applies without a restart; a process already running on a channel
you drop stops once it has been idle for its timeout. A plan session is offered only jira-review's reads
(`search`, `issue`, `transitions`), and a review session none. A call is
decided as an `[[mcp_server]]` tool's is: the signed policy first, under the `tool` kind
and the namespaced name, then the lists in the plugin's `[[plugin]]` entry, by the
plugin's own name for the tool. A signed denial wins, then the entry's `deny`, then its
`ask`; its `allow` runs a tool without asking only while the signed bundle is trusted. A
tool that neither names is asked. The manifest's `read`/`write` hint is shown on the card
and never decides anything. A tool the manifest marks `consequential = true` is never
run because something allows it by name, neither the bundle nor the entry's `allow`: the
node adds a required `operation_id` to its schema (at least 8 ASCII letters, digits or
dashes and nothing else, `^[A-Za-z0-9-]{8,}$`, the same rule as `pr_merge`, `mr_merge` and `deploy`;
kept by the node and never sent to the plugin), asks every call, and runs one
unattended only under a `plugin_call` [grant](../reference/configuration.md#granting-authority) naming that exact
call, which its card shows. An allowed call is recorded under its `operation_id`, so
the same id and arguments again return the recorded outcome rather than running twice.
The entry's `deny` and `ask` still apply:

```toml
[[plugin]]
name = "sql-review"
allow = ["query", "describe"]   # by the plugin's own tool names; `*` globs
ask = ["explain"]
deny = ["drop_*"]
timeout_secs = 120              # one call; 0 or unset is 60
idle_timeout_secs = 900
# require_preview = false       # allow its cards without a shown preview (default true)
# channels = ["work"]           # offered only here; unset is every channel its credentials allow
```

Each call carries a caller context in `params._meta.tracon`: the plugin and tool, a hash
of the arguments, who is calling (an agent, its session and harness, or `external`), the
channel, the approval it was allowed on if any, a 30-second expiry, a nonce, and the
sha256 of the instance's `TRACON_PLUGIN_TOKEN`, all signed with the node's identity key
(the `TRACON_NODE_KEY` it was started with). A plugin refuses a context for another
process, another call, a stale or replayed one, or one the node did not sign. The wire
format is in sql-review's README, "Caller context wire format, v1". Arguments must have a
canonical form, so a float is refused before it is asked: pass decimals as strings.

The same context lends the call, in `credentials`, each credential the channel binds that
the running build declares, as its environment fields. One the manifest marks
`lend = "approved"` is lent only to a call run from a card you approved, never to one the
policy or the entry allowed outright. An undeclared credential is never lent, and none
is ever in the plugin's environment. The card for a plugin's tool shows the version the
call was asked on, its hint, the hosts it says it reaches, and what an approved run is
lent. An approved call runs only on that build: if the plugin was updated or rolled back
while the card waited, the card says so and allowing it runs nothing, and the same call
asked again is a new card on the build active then. A call holds its
process for as long as it runs, so the idle stop counts from the end of the last call.

When the card for a plugin's tool opens, the node asks the plugin what the call would
do (`tracon/preview`), with a context made as for an asked call: no approval, and
nothing marked `lend = "approved"`. The card shows the preview's heading and its body
(a diff, a table, or the statement, as Markdown), marked "not previewable" when the
plugin cannot show the effect. A plugin that has no previews gets the generic card. One
that refuses is shown refusing.

Allow needs a preview by default. It is refused unless the card was shown the plugin's
preview of the call exactly as it would run, your edit included; a "not previewable"
answer counts as shown. A plugin that has no previews, or whose preview refuses, fails or
times out, can't be allowed until you opt it out with `require_preview = false` in its
`[[plugin]]` entry. The card disables Allow and names that setting. Reject and Request
changes always stay open. The node enforces this when it records the answer, so an answer
from the API, a peer or the queue's inline card is held to the same rule; one that showed
no preview is told to open the card, and a push for such a card opens it. Calls the
policy or the entry allow outright never make a card, so they are unaffected, as are
node tools and the tools of an `[[mcp_server]]` without `preview = true`. The preview's token, the
version it was taken against, stays with the node; the page is shown only its hash,
and your answer sends that hash back, so an answer read from an older preview (another
tab opened since) decides nothing. An approved call carries the token as
`preview_token` in its signed context. The plugin applies against it and, if what it
names has moved since, refuses with `data.stale` and sends nothing. The approval then
fails as stale (not uncertain), and `approval_status` says `stale: true`, so the agent
calls again for a fresh card. When you edit the call, the page asks the plugin to preview
the edit (`POST /api/approvals/{id}/preview`) once you pause. That preview's token replaces
the kept one, and Allow waits until the shown preview is of the call as edited.

A tool's string argument may be marked `"x-tracon-format": "<format>"` in its input
schema, naming `markdown` or a format a plugin owns (manifest `formats`). Marked
arguments are the card's prose; marked ones inside an array's items make it the card's
list of items. Prose in a plugin's format is shown as that plugin renders it to Markdown
(`tracon/format/convert`, a pure function lent nothing), an edit is rendered again as
you type, and the source is one click away. If the owner is removed or cannot answer,
the card shows the source. The contract for previews, tokens and formats is in
[docs/reference/plugins.md](../reference/plugins.md#previews-and-formats).

### Plugin pages

A plugin whose manifest has `[ui]` (an `entry` under `ui/` and a `title`) gets a page in
the interface's **Plugins** section. Opening it starts the plugin for the channel if it
is not running (the page says "Starting" meanwhile) and frames the plugin's `ui/` files,
which the node serves itself on its own origin, under `/plugin-ui/t/<token>/`, so the
page opens wherever the interface does: on the node's machine, from the phone, from
another machine through the node's sign-in. A plugin on another node is opened by going
to that node's interface; nothing is relayed through the mesh. The token in the address
is minted for that plugin and channel, and opening the page also needs your sign-in.
The page never has the interface's origin: the node's answer and the frame both sandbox
it into an opaque origin, so it cannot read the node's cookie or storage, and the node
refuses its requests everywhere but its own path. What the page asks of
`api/...` reaches the plugin's process for the channel as your request: the node passes
the method, path, body and a few headers, and adds a `tracon-context` header holding the
same signed caller context a tool call carries, with kind `operator`, tool `tracon/ui`,
and `arguments_sha256` the hash of `{"body_sha256", "method", "path"}` for that request.
A credential with `select = "profile"` lends such a request only the binding its
`?profile=` query parameter names, or the bare one without it, and one lent only on
approval is never lent to a page.
A page's changes must come from its own (opaque) origin, and they are logged to the
channel's external log under `/plugins/<name>/ui`; reads are not logged. `deny = ["ui"]`
in the plugin's `[[plugin]]` entry (or a signed policy rule denying `<name>__ui`) turns
its API off; its files are still served.
Every URL a plugin's page uses must be relative (Vite's `base: './'`, `fetch('api/x')`),
since it is served under `/plugin-ui/t/<token>/`. A page cannot keep anything in
`localStorage` or cookies (an opaque origin has neither), and the page's API is reached
by request and answer only: a WebSocket is not proxied.

### A plugin calling the node

A plugin can call the node back, as itself, for what it cannot do alone: put a card in
front of you, push you a notification, use another plugin's tool, or create, read and follow
work items on its channel's ledger. It names the
methods it calls in its manifest, and the install card lists them under **Calls the
node**:

```toml
node_methods = ["approval/request", "approval/status", "approval/withdraw", "notify", "tools/call",
                "work/create", "work/show", "work/list", "events/subscribe"]
```

A plugin that names any is started with `--node-socket <path>` as well: a socket the node
serves for that one start, in the same 0700 directory as the plugin's own, gone when the
start ends. Each request is a JSON-RPC 2.0 call, `POST /` with a JSON body and
`Authorization: Bearer <TRACON_PLUGIN_TOKEN>`. Any other token, an earlier start's
included, is refused with HTTP 401 (`-32001`), and a method the manifest does not name
with `-32601`. The node knows which plugin and channel a request is from by the socket it
arrived on, never by what the request says. Errors: `-32602` for params the method does
not take, `-32003` for a refusal (`data.decision` is `denied` or `asked` for a tool call
or a `work/*` call),
`-32000` for a failure.

- **`approval/request`** puts a card in your queue: `title` (one line, up to 200
  characters), an optional Markdown `summary`, and `content`, a list of 1 to 64 blocks
  (512 KiB in all), each in a format the node renders: `{format: "markdown", text}`,
  `{format: "diff", text}` (a unified diff), `{format: "word_diff", before, after}` (a
  text before and after, which the page diffs by word itself: words taken out struck
  through, words put in highlighted, both texts a click away), `{format: "table", rows:
  [{key, value}]}` and `{format: "source", text, language?}`, each with an optional
  `title`. `request_key` makes a repeat while the card waits return that card (otherwise
  identical content does), and `expires_secs` shortens its wait. It returns
  `{approval_id, state: "pending", new}`. The card names the plugin as who asked. A plugin
  raising one while it serves an agent's call passes that call's `_meta.tracon` as
  `on_behalf`: once the node has checked the signature is its own, for this instance and
  channel, issued in the last ten minutes, and from an agent, the card is that agent's
  session's as well, so the session waits on it and hears your decision. A card takes no
  edit: allow it, reject it, or ask for changes.
- **`approval/status`** takes `approval_id` (or `approval_ids`) of cards this plugin
  raised on this channel and waits up to `wait_secs` (at most 45, the default) for a
  decision, as an agent's status call does: `still_waiting`, `approved`, `rejected`,
  `changes_requested` (with your `notes`), `expired` or `withdrawn`. Allowing a card runs
  nothing on the node; the plugin does what it asked to once it reads `approved`.
- **`approval/withdraw`** takes `approval_id` and a `reason`, and takes back a card the
  plugin raised on this channel while it still waits: once it is moot, say because you
  decided the same thing in the plugin's own page. The card leaves your queue at once and
  ends `withdrawn`; its page and the session's audit say the plugin withdrew it, with its
  reason, not that you decided it or that it expired. A card already decided, expired or
  withdrawn is left as it is and its state returned, so a retry is safe. Another plugin's
  or channel's card is refused with `-32602`.
- **`notify`** takes `title`, `message` and an optional `path`, and pushes to your
  devices as `notify_operator` does, its title led by the plugin's name.
- **`tools/call`** takes `name` (`<plugin>__<tool>`, another plugin's) and `arguments`,
  and calls it as the plugin: its caller context names kind `plugin` with
  `caller.plugin` set. It is decided as the operator API's calls are, by the signed
  policy and the callee's `[[plugin]]` entry, logged on the channel's external log under
  `plugin:<name>`. One that would be asked is refused, naming the allow that would let it
  run, unless the plugin passes `hold`.
- **`hold`**, on any of the policy-decided methods (`tools/call`, `work/*`,
  `events/subscribe`), has a call that would be asked put to you as an agent's is,
  instead of refused: the plugin gets an `approval_id` at once, with `request_key` and
  `expires_secs` as on `approval/request` and `on_behalf` too. The card shows the callee's
  preview and takes your edit; once you allow it, the node runs the call as the plugin,
  with your edit, and the plugin reads the outcome and the call's `result` with
  `approval/status`. A denial is never turned into a card, and a grant naming the call
  still allows it with no card.
- **`work/create`** creates a work item on the plugin's channel: `title`, and optionally
  `body`, `priority` (a level's name or a number), `project` (a repository's remote URL,
  which resolves to the project a session there would use, or a project's name or id)
  and `origin_ref` (the plugin's own reference for it, up to 256 bytes, which the node
  keeps and never reads). The node stamps the item with the plugin's name as its origin,
  from the socket, and the task page shows "Created by plugin `<name>`". **`work/show`**
  and **`work/list`** return what the `work_show` and `work_list` tools return on the
  plugin's channel; `work/list` also takes `origin: "self"` for only the items this
  plugin created. All three are decided by the signed policy as `work_create`,
  `work_show` and `work_list`, with the plugin's name as the `plugin` argument, logged
  like `tools/call`, and held only with `hold`. The shipped working agreements (from bundle v30)
  allow them.
- **`events/subscribe`** takes `topics` (`["work"]`), a `cursor` (`null` to start from
  now) and `wait_secs` (at most 45), and returns as soon as an item the plugin created
  on its channel changes, here or on a peer: when it is created, edited, taken by a
  session, planned, published, merged, closed or deleted. Each event carries the whole
  item as `work/show` renders it, and changes to one item since the cursor come as one.
  The cursor is the node's own and survives restarts for a week; an older one, or one
  from another node, is refused with `data.reason = "cursor_expired"`, and the plugin
  resyncs with `work/list { origin: "self" }`. Decided by policy as `events_subscribe`,
  which the shipped working agreements allow from bundle v31.

### SQL

The node runs no SQL of its own: the database tools are the
[`sql-review`](https://github.com/cosmicspork/sql-review) plugin's. Install it with
`tracon plugin add cosmicspork/sql-review`, and bind each database's **read-only**
account to the channels that may query it as a credential: `sql-read` is the default
profile and `sql-read-<profile>` any other, with the same `DB_*` fields `sql-review`
reads standalone (`DB_BACKEND`, `DB_HOST`, `DB_PORT`, `DB_SERVICE`, `DB_USER`,
`DB_PASSWORD`, or `DATABASE_URL`). The shipped working agreements (from bundle v25)
allow `sql-review__query` and `sql-review__describe` unattended (a node still on an
older bundle asks for them until you sign the new one); anything else the plugin offers
is asked. The read-only account is the boundary: `sql-review` classifies a
statement as a read or a write, but that is not a security control, so an account that
can write is never bound as `sql-read`.

### Jira

The node talks to no Jira of its own either: the tracker tools are the
[`jira-review`](https://github.com/cosmicspork/jira-review) plugin's. Install it with
`tracon plugin add cosmicspork/jira-review`. It is lent the channel's `jira` credential
(or `jira-<profile>`, for a call's `profile`): `JIRA_URL` with `JIRA_EMAIL` and
`JIRA_TOKEN` for Jira Cloud, or `JIRA_PAT` for Data Center. The shipped working agreements (from bundle v26) run its reads unattended
(`jira-review__search`, `jira-review__issue`, `jira-review__transitions`); its writes
(`update`, `comment`, `create`, `link`) are asked, each card showing the plugin's preview
of the change, and an approved write fails as stale if the issue moved since the card
was read. `jira-review__transition` is consequential: asked every call unless a grant
names it. A description or comment written in Jira wiki markup is shown on the card as
jira-review renders it, since it owns the `jira_wiki` format. Past approvals of the
Jira tools the node had before the plugin still open, their wiki markup shown as source.
