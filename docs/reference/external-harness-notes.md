# The external harness, and what it costs

Written during the work, alongside the `[external]` mode. What the architecture
does not have room for: the guarantee this mode gives up, why it was worth giving
up, and the shapes that were not obvious until they were built.

## The gap it closes

The tools were only ever reachable from inside the boundary. A harness the
operator runs themselves — the ordinary case of sitting down at a terminal —
had no path to them, so the operator's own work went back to the CLIs, which
means back to a credential in a file the agent can read. The node held a better
answer and could not offer it to the case that comes up most.

## What changes when the harness runs as the operator

`ARCHITECTURE.md` says it plainly for the boundaried case: if action
credentials sit on the same UID as the harness, the agent has Bash and can read
them. Outside the boundary that is the situation, and no amount of care in this
mode changes it.

So the claim shrinks, deliberately, from

> the harness cannot read the credential and cannot reach the operator API

to

> the harness never needs the credential, and every call it asks the node to
> make is decided by policy and logged on its channel.

That is worth having. It removes the reason to go looking, it puts a card in
front of the operator for anything the bundle does not name, and it leaves a
record of what was asked for. It is not the boundary, and the interface, the
README and the config comment all say so rather than letting the word "brokered"
imply more than it means.

Three consequences follow, and none is mitigated in code:

- **Loopback self-approval.** The door is the operator API, and so is the
  answer: a process on this machine that can call `POST /mcp/external/{channel}`
  can also call `POST /api/permissions/{id}/answer`. An agent with Bash could
  approve its own card. The door and the answer share one trust, and splitting
  them would mean a second credential the operator has to hold for their own
  machine. A future `[external] answers_need_token` could tighten this; it was
  not built, because a node where that matters should not have `[external]` on
  at all.
- **Credential reach follows the channel.** A credential bound to a channel you
  never attach to stays out of reach, and that is the whole of the containment
  here. Keep production credentials on a channel this mode does not touch.
- **The node itself is within reach.** Its service, its unit and `node.toml`
  belong to the operator, so a harness running as the operator can restart, stop
  or reconfigure the node. That a session cannot restart the node gating it holds
  inside the boundary, where only the CLI and the desktop app reach
  `service.rs`.

## A gateway in front of the external door

A gateway such as agentgateway, proxying to `/mcp/external/{channel}` from the
node's own host, arrives from loopback, and loopback is the operator here: every
agent behind it is treated as you, on a router that also answers approvals. From
another host it would need the operator token, which opens the whole operator
API. Neither is what an agent off this host should get. Use `[remote]`
([remote agents](../guides/remote-agents.md)): its own listener, admitting only a
gateway's signed token for the channels that gateway lists, with content tools
only.

## Shapes that were not obvious

**A session was mandatory, and it was the interesting part.** It no longer
carries the asking. `Verdict::Ask` used to reach the operator through
`Manager::ask_permission`, which needed a live command channel and a
`permission_request` row keyed onto the session, and the call blocked until
the operator answered. A client that gave up waiting left a card that ran
nothing when allowed (#272). A brokered call the operator decides is now an
`approval` row the channel owns: the call returns `awaiting_operator` with its
`approval_id` at once, the operator's queue shows it beside permission
requests, allowing it makes the node run the call (with any edit, held to the
same refusals) and keep the result, and the caller reads that result with
`approval_status`, for one id or a list. An edit is checked against the tool's
`inputSchema` before anything is decided, from a registry that does not depend
on which credentials the node holds, and may not change the arguments that
name the target. A refusal carries the operator's reason, and "request
changes" settles the approval as `changes_requested` with their notes rather
than keeping it open the way a review revision does: the agent's revised call
has new arguments, so it is a new `request_key` and a new approval anyway. Every harness asks this way, the
boundary harness included; only a harness's own permission prompt (an external
harness asking to run a command) still waits, because the harness itself does.

**A call to a tool the channel does not offer is refused before policy.** A
name that is not in what `tools/list` gives the caller (a typo, a name the node
no longer has, a forge tool on a channel without its credential, a tool of a
plugin that is not installed) used to reach the policy like any other, so the
operator was asked to allow a call that could only fail once allowed. It is now
refused at once, with no card and nothing run or kept: `no tool named <name> on
channel <channel>; nothing was asked or run`, or, for a forge tool, the
credential the channel lacks. A plugin's tool whose plugin is installed but not
offered on the channel, and another server's tool that cannot be reached, keep
their own reasons, also given before anything is asked. A session's calls and a
plugin's node-socket `tools/call` are refused the same way.

A `report_issue` draft had the same gap: nothing took its `issue_id` back, so
an agent learned its draft was published only by searching the repository's
issues (#362). `issue_report_status` closes it on the same wait contract,
returning the published number, URL and title, or the operator's discard
reason.

The next four shapes describe the attached session external harnesses had
until they stopped getting one; see "No session at all" below.

**A `Supervisor` was the wrong thing to reuse.** It owns a harness handle, a
runner, a container, a budget and a turn model, and stubbing all five to get a
permission loop is more code than the loop. The attachment's loop now handles only a
pause, a resume and the end.

**The row's honest placeholders.** `repo_path` is empty because no repository
was involved, and that immediately turned up in `recent_repos`, which groups
every session by path and would have offered an empty entry in the picker. It
filters on `harness_id` now. `budget_tokens` is recorded and never enforced:
this node brokers no model call for an external harness, so there is nothing to
count, and the interface hides the number rather than showing a full budget
that will never move.

**The operator door, not the harness one.** The harness listener carries no
auth middleware, on the argument that everything able to reach it is already
inside the boundary. A channel-addressed door there would have handed every
boundaried session the run of every channel. On the operator router,
`auth::guard` already answers exactly the question this mode asks: loopback is
the operator, anything else presents the token.

**Review was absent by surface; now it names its worktree.** The first cut left
`submit_review` and `work_close` out, on the reasoning that review needs a
worktree the node made and closing ends the session holding the item. The first
was narrower than it read: the gate was only that an attachment's row carries no
worktree. So the harness names one, and the node accepts it when the
repository (the worktree's common git directory, not the worktree's own path)
is under `[external] repo_roots`; the target records it, and staleness, the
diff editor, and publishing read it from there. Checks are skipped, because the
operator's toolchain is where the operator runs them. The `[review]` cap on lines and files
applies all the same, before anything else runs. Ownership is by channel
rather than by session, since an attachment that idles out comes back as a new
session. `work_close` takes an id, and refuses an item a running session holds,
since closing it would end that session. What stays absent is `review_verdict`,
which belongs to a review session the node starts.

**The ledger was write-once; now it is kept.** With only `work_ready`,
`work_discover` and `work_close`, a harness could not read a blocked or closed
item, fix a title, reprioritise, or undo a mistaken item, and making the ledger
the source of truth meant going around the broker to the operator API.
`work_list`/`work_show` read it (by `project` name or a `worktree`), and
`work_update`/`work_delete` change it after the operator allows each call. Every
id is resolved on the caller's channel, which also closed a gap where
`work_close` would close an item on any channel by id.

**Review could only open a change; now it can update one.** An external
harness most often works on a branch that already has a pull or merge request
(review feedback, a rebase), and publication's `gh pr create` failed there after
the operator had approved. `submit_review` now takes `change` (the number, fixed
at first submit) and `forge` (a description, a comment, or neither), separate
from `title`/`body`. (Later, `note` became the operator's summary and `body` a
short description for the repository's reviewers, at most 1,500 characters.) Submit reads the change
through the brokered CLI, refuses one that is closed, from a fork, or for another
branch or base, and pins the branch head it held as the lease. A worktree that
does not build on that head must say `rewrite: true`; the push is then forced
only over the lease, and never published unattended by a grant. A new submit
for a branch that already has an open change is refused with its number rather
than failing at publication.

**A rejection is final; a request for changes is the way back.** Resubmitting
with `review_id` revises a review that waits on a verdict, one the operator
sent back with `changes_requested`, or one already published (to update the
change it opened). A rejected review is closed: `submit_review` with its id is
refused at once, before the worktree is captured, quoting the operator's
reason and saying to submit the work again without `review_id`, which opens a
new review. `review_status` on a rejected review carries the same next step in
its `message`. It used to fail only after the capture, with an error saying
the review was being published, which sent the agent to wait on a verdict
already given (#999).

**Merge order lived only in prose.** A harness splitting work into changes that must
land in order wrote "merge after review …" in the body, and nothing stopped the
operator approving the later one first. `submit_review` now takes `after`, the
`review_id`s on the channel that must land first (replaced on resubmission, kept when
left out). Unknown ids, rejected reviews and cycles are refused at submit, and
`review_status` returns `after` with each dependency's state. Approval waits until each
is approved, published and, when it opened or updated a change, merged; the operator
can approve anyway, which records why as the verdict's reason. A harness's own review
is not followed on the forge (there is no session to hang the looks on), so the node
asks the forge once whether such a dependency's change merged when the dependent's
page is read or approved.

**Marking a draft ready was the operator's to do by hand.** A harness asked to
review draft changes and mark the good ones ready had no tool for the last step,
and `gh pr ready` from the host is the unbrokered write the working agreement
rules out, so the operator ran it themselves. `pr_ready` / `mr_ready` take the
change and `ready` (true unless it says false, which makes it a draft again),
and are asked like any other forge write. A change already in that state is
answered with `already: true` and no write; a closed or merged one is refused.
GitHub's REST API cannot clear `draft`, so the GitHub side goes through the
GraphQL mutations; GitLab's REST update has no draft field either, so the
GitLab side rewrites the title's `Draft:` prefix, as GitLab's own button does.
Drafting the change of a review the harness submitted on its channel, once a
publication of that review pushed to it or opened it, is not asked, as for a
session (#1001); marking it ready, or touching any other change, still is.

**A pipeline could only take its default inputs.** `pipeline_run` sent a ref
and variables, and GitLab does not let a variable set `spec:inputs`, so a
project whose `.gitlab-ci.yml` gates jobs on an input (a component's
`build-dev-images`, say) could only be started with its defaults, which under
the standard-deployment component deploy the branch to staging. `pipeline_run`
now takes `inputs`, name to string, boolean or number, sent as the create
pipeline API's `inputs` with their types kept: an input declared `type:
boolean` refuses the string `"true"`, which is why variables, which are
always strings, are not reused for it. The operator's card names each input
with its value beside the ref and the variables' names, since the value is what
decides which jobs run. An input whose name or value names production is
refused as a variable is, and both are now refused before the operator is
asked rather than after. `pipeline_retry` takes none: a retry runs the
original pipeline's jobs with the inputs it was created with. GitLab takes
`inputs` on this API only in recent releases.

**A resubmission can retarget its base until the change opens.** A stacked
review whose base branch was squash-merged and deleted pushed its branch, then
failed to open, and the resubmission against main kept the stale base and
refused `rewrite` for lack of a change. Without a change, a resubmission's
`base` now replaces the stored one, and `rewrite: true` leases on what the
forge's branch holds (this review's last confirmed push when the forge cannot
be asked); a branch the forge does not have is an ordinary first push. With a
change, a different `base` is refused, since the forge owns that change's base.
A fresh submit of a commit already waiting for a verdict, with the same title
and body, is a retry answered with that review (`already_submitted`) only when
its `base` matches or is left out. Naming another base revises the review
under the same rule, rather than handing back the old target.

**A review can push straight to its base.** A repository's build-out commits
to `main`, and `submit_review` with `branch` equal to `base` half-worked there:
publication pushed the base, then failed to open a change from the base into
itself. Such a target is now `direct`: approval fast-forwards the base from the
commit the revision was captured against (refused, with nothing pushed, if the
base moved since), opens no change, and returns the branch's address, as a first
commit into an empty repository does. The push is never forced, a `rewrite` or a
`change` with it is refused at submit, and the approval card cannot rename its
branch. Nothing opts in, so the operator is warned instead (`[publish]
warn_direct`, on by default, overridable per repository and per channel), and the
card shows what protects the base on the forge: GitHub's rulesets for the
branch, its classic protection where the credential can read it, or GitLab's
protected branch. A base that requires a pull request is named as a push that
will be rejected; submit still goes through, since the forge decides, and a
rejected push is a publication error with the forge's message.

**A pull request can come from a fork.** One `project` was both the push
remote and the repository the change was opened on, so contributing upstream
had no path through review: the upstream refused the push, and the fork opened
the change against itself. `submit_review` takes `head_project` (GitHub only):
the branch is pushed there, `gh pr create --repo <project> --head
<owner>:<branch>` opens the change, and the target keeps both. Submit asks
GitHub for `repos/{head_project}` and refuses unless its `parent` or `source`
is `project`. Resumption's lookup (`gh pr list --head <branch>`) matches a
branch name across every fork, so a listed change counts as this
publication's only when it comes from a fork exactly when the target has one,
and from the head's owner (`headRepositoryOwner`). A new change's base is read
from the upstream, not from the fork. A fork cannot carry a `direct` or first
push. GitLab's `mr create --head` is left for later.

**One session per client, not per channel.** The first cut keyed the
attachment on the channel alone, so two terminals on one channel shared a
session: one card queue, one pause, one idle clock, one log. `initialize` now
mints an `Mcp-Session-Id` and returns it as the transport specifies; the key is
(channel, id), and the id is stored as the row's `harness_session_id`. An id the
node no longer holds is not refused with the 404 the spec allows: the client
attaches again under it, because a client that mishandles that 404 would lose
its tools until it restarts, and the node gains nothing by insisting. A client
that echoes no id keeps the old shared attachment. Pause became per client with
it — the paused row is the fence, found again by id after a restart — while
Stop stayed the channel's kill switch, and reviews, reports and `ask_operator`
keys stayed channel-shared so a reattached agent picks up where it left off.

**No session at all.** Per-client sessions keyed on `Mcp-Session-Id` did not
survive contact with the clients. Claude Code 2.1.289 starts a new MCP session on
every resume and restart, re-initializes on a 404 (one 404 made three), never
sends `DELETE`, and opens with a `server/discover` probe carrying no id; omp
holds the id only in memory. Every launch added a row per channel that read
"Attached" for an hour after the process was gone. So the door hands out no id
and reads none, and an external call runs as `Caller::External { lane }` with no
session row (`proposal-external-stateless`).

What the row used to carry moved to where it already belonged:
- The log is the channel's `external_event` table, labelled by lane. Only a
  `tools/call` writes to it, so connecting leaves no trace.
- Reviews, reports, approvals, questions and authority actions record no
  session (the columns became nullable by editing the stored schema, because
  `review` and `candidate` are referenced and a rebuild would have needed
  foreign keys off), and reviews and approvals record the lane.
- Ownership is the channel's external callers. Session-scoped grants never
  match, and `retain` refuses `scope: session` rather than widening it.
- The one fence is the channel's Stop, renamed from Clear to Start for lifting
  it. Per-agent pause went with the session; a channel-wide pause from an older
  node fences like a Stop, and a paused row an older node left becomes one at
  startup.

The lane is what the operator reads instead of a card per session.
`tracon external lane`, run by Claude Code's `headersHelper` in the agent's
working directory, prints `<repository>:<branch>` (the repository named by its
main checkout, so a linked worktree keeps its name) and, in a header of its own,
the agent's pid. The pid is display only: the node notes it with the process's
start time and says a lane is running while one such process is alive, which is
only meaningful because the door is on the operator's own machine. A label is
never authority; any caller can send any label. Two agents in one worktree
share a lane and read as two running processes.

Mesh contract 4 came with it, because a contract 3 peer cannot read a null
`session_id`. A peer does not mirror a session-less approval card: it has no
session to hang the card on, so the card is answered on the node that holds it.

**A notification is `202` with no body.** The door used to answer
`notifications/initialized` with `200` and `{}`. Claude Code takes that, and
Codex CLI 0.175 does not: its client reads it as a broken transport and closes
it ("Transport channel closed, when send initialized notification"), so every
channel listed no tools (#1499). Streamable HTTP from 2025-06-18 says a
notification or a response the client sends is `202 Accepted` with no body, and
both doors now say exactly that. The same pass made the rest of the transport
hold: an `MCP-Protocol-Version` the node does not serve is `400` (a missing one
means 2025-03-26), a batch is answered element by element under 2025-03-26 and
refused with `400` under the revisions that dropped batches, a body that is not
JSON is `-32700`, an `initialize` asking for an unknown revision is answered
with the node's newest (`2025-11-25`) instead of an error, and a cross-origin
request is `403` before its credential is looked at. Claude Code's
`server/discover` probe carries no id, which makes it a notification by shape;
it is still answered as a request with a `null` id, the unknown-method error
Claude Code was observed to fall back on, rather than a `202` it has not been
seen to take.

**Both eras on one endpoint.** MCP 2026-07-28 drops the handshake and
`Mcp-Session-Id`: every request carries its revision and the client's
capabilities in `params._meta`, mirrored into `MCP-Protocol-Version`,
`Mcp-Method` and `Mcp-Name` headers, and a server must answer
`server/discover`. The spec lists "modern client, legacy server" as failing, so
the node became dual-era (`mcp::protocol`) instead of switching: a request whose
`_meta` names a revision, or whose version header names a modern one, is served
as 2026-07-28 (headers checked against the body, `-32020` on a mismatch,
`-32602` without capabilities, `-32022` with the supported list for an unknown
revision, `404` for a method that era does not have, including `initialize` and
`ping`, `resultType` and `serverInfo` on every result, `ttlMs: 0` and
`cacheScope: "private"` on `server/discover` and `tools/list` because the tool
set follows the channel, its credentials and plugins). Everything else is the
legacy path, unchanged. `subscriptions/listen` is acknowledged with no
notifications agreed to (the node announces `listChanged: false`) and closed at
once with the graceful-closure result, rather than holding a stream that would
never carry anything.

The worry with answering `server/discover` was Claude Code, which probes with
it and falls back on the error. Captured against a branch build, Claude Code
2.1.341 sends the probe with an id and full 2026-07-28 `_meta`, and once it gets
a `DiscoverResult` it lists tools in the modern form with no `initialize`; with
the old `-32601` it falls back to `initialize` at 2025-11-25. Both work on both
doors. The id-less probe seen from 2.1.289 is still answered with the legacy
`-32601` and a `null` id, so that release keeps falling back. An unknown or
unoffered tool stays an `isError` result that says why (which credential is
missing, which channel does not bind it) rather than 2026-07-28's `-32602`:
the model can act on the words, not on the code. The node's own transport
refusals (no token, a stopped caller, the door closed) moved from `-32001` to
`-31001`, outside the range JSON-RPC and MCP reserve. The plugin socket stays
on 2025-06-18 and keeps its codes.

## Files the node hands an external harness

A session's files go into its workspace (`.tracon/attachments/`, `.tracon/output/`),
which an external harness does not have. The node's place for files it hands the
external harnesses of a channel is `$XDG_RUNTIME_DIR/tracon/external/<channel>/`, on the
node's own host, where a harness the operator runs beside the node reads them with its
own shell (`node/src/external_files.rs`). Directories are 0700 and files 0600, so only
the operator's user reads them, and anything older than 24 hours is pruned when the node
starts and every hour after. A node with no `XDG_RUNTIME_DIR` (one in a container, a
service with no login session) has no such place: whatever would have been handed is
said not to be kept, and why, and nothing else changes.

What lives there now: `output/<run-id>/stdout` and `stderr`, a provider CLI's whole
output (`provider_cli_run`), redacted of the credential's values. The result gives the
absolute path of a stream that was cut.

## The policy change that came with it

Comments stopped being allowed unattended in the same bundle (version 5). The
old rule reasoned that a comment moves nothing, which is true of the ticket and
not of the person reading it: the agent speaks in the operator's name where
colleagues see it. With edits and creations arriving as tools at the same time,
the line "writes to the tracker are asked" is easier to hold and easier to
explain than a split between kinds of write. Reads stay free.

## Left for later

- External review decisions and question answers are logged on the channel's
  external log, which the event-based metrics do not read, so an external
  agent's interventions and wait times are missing from them.
- `external_event` grows without a retention policy, and it is not mirrored, so
  a peer's interface does not show another node's lanes.
- A session-less approval card is answered only on the node that holds it.
