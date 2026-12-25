# Configuration

`node.toml` is optional; every key has a default. When the node writes it (Settings,
`tracon repo set`, `tracon mesh init`, an approved egress ask), it edits the file in place:
your comments, key order and formatting stay, only the keys that changed are touched, and a
result that would not load is refused before anything is written. Each write is recorded
with who made it and which keys it changed, and pushed to your subscribed devices
("node.toml changed: ... by ...").

Keys that name a program the node runs (`[runtime.podman] podman`, `gh`, `glab`, `git`, the
builder's `buildctl`) or a file or directory it reads, sends on or writes
(`embed.api_key_file`, the builder's certificate, registry and token paths,
`docs.export_dir`, `worktree_root`, `repo_roots`,
`state_mount`) are held to a path guard, so neither an agent nor a stolen session can
point one at something an agent wrote or at a secret. In short:

- a program is an absolute path or a bare name on the node's `PATH`, is called exactly
  what its key runs, and lives where no agent can write and only root can, or under a
  package manager's prefix (Homebrew, `~/.local/bin`, `~/.cargo/bin`), where your own
  user may;
- a secret file lives in `~/.config/tracon/secrets/` (on macOS, `secrets/` beside
  `node.toml`) or `/etc/tracon/`;
- documents export into the node's own export area (`~/.local/share/tracon/exports` on
  Linux), or into a directory you marked by creating a `.tracon-export` file in it,
  which must be outside anywhere an agent can write.

An edit that breaks a rule is refused with the reason. A file that already breaks one
still starts, with a warning naming the key; the node refuses to run such a program or
write such a directory until it is fixed, and still reads a key file you placed outside
the secrets directory, until you move it. The rules in full are in
`docs/ARCHITECTURE.md` ("The path guard").

Some keys apply to the running node at once: `[[repo]]`, the `[session]` defaults (budget,
timeouts, default channel, claim grace, suspend-after), `[publish]`, `[github] dispatch`,
`[supervision]`, `[review]`, `[notify] contact`, `[memory] promote_at`, provider prices,
`[sandbox] approved_images`, `[sandbox] build` and `egress` and the `[docs]` export keys,
from the next session, turn,
check or push. The rest wait for a restart, and every screen of the interface says which
until then ("node.toml changed: restart to apply ..."), with one **Restart**. The same
control is in Settings › Nodes › Restart on every node, whether or not a change is
waiting (a restart into an unchanged file clears what the node holds in memory); the card
also says how this node restarts, what the restart applies, and why it cannot where it
cannot. With nothing running and no session live, **Restart** restarts at once. Otherwise
one step names the running turns, checks, reviews and plugin instances and the live
sessions a restart ends, and offers **Restart when they finish** (it stops taking new
sessions, turns and review submissions and waits for the running work, 30 minutes at
most, then gives up and says why), **End them and restart now**, or Cancel. A restart
that is waiting can be withdrawn (**Don't restart**) or hurried along. What is running is
kept current as turns start and end. The same is `POST /api/admin/restart` with
`{"mode": "when_idle" | "now", "expected_hash": "<GET /api/restart's config.hash>"}`. It
is an administrator's action, confirmed with a passkey from anywhere but the node itself,
and works under the user service and in a container restarted whenever it exits
(`TRACON_RESTART_BY_EXIT=1`, set by the Kubernetes manifests), where the node exits for
the kubelet to start it again.

A node keeps the last file it ran well on as `node.toml.last-good` (following live edits
once they have run), and puts it back after three starts in a row that died before
serving, when the file is to blame: it does not load, or a key that waits for a restart
differs from last-good's. The failed one is kept as `node.toml.failed-<ms>`; see
[RECOVERY.md](../RECOVERY.md). The full set, with defaults:

```toml
node_name = "<hostname>"            # how this node is named in the mesh

[harness]
id = "claude"                       # "claude" or "native": the harness for a model the node cannot
                                    # classify; the rest follow their credential. An unknown id
                                    # refuses to start; a retired one (omp, opencode) is migrated to
                                    # "claude" as the file loads, with the original kept beside it
                                    # (docs/RECOVERY.md).
version = "2.1.335"                 # pinned; empty means the version this node's release
                                    # carries. Checked twice — `--version` in the runner, and the
                                    # handshake's own report — and a session whose harness reports
                                    # another version, or a protocol revision this node was not
                                    # written against, fails with that reason rather than running.
tools = []                          # the only tools a session may use; empty is the harness's own set
                                    # (a list without the harness's shell leaves nothing to commit,
                                    #  so nothing to review)
subagents = false                   # Claude Code: add its `Agent` tool, so a session can hand work
                                    # to sub-agents, each spending the session's budget. Their calls
                                    # are asked like the session's own (tracon-agent: always on)

[harness.subagent_limits]           # tracon-agent's sub-agents
depth = 1                           # how deep they nest: 1 lets the session start them, not them
parallel = 4                        # working at once; the rest wait for a place
requests = 200                      # a run's model requests before it is told to wrap up;
                                    # stopped at half as many again
park_secs = 420                     # idle this long, one is parked (a message starts it again)

[boundary]                          # what the node keeps of its runtime, whichever it is
# stop_timeout_secs = 10            # between a stopped harness container's SIGTERM and SIGKILL; also
                                    # the pod's terminationGracePeriodSeconds. network, subnet,
                                    # gateway_ip, gateway_image, harness_image and start_machine
                                    # configured what older releases ran; they are ignored, with a
                                    # line in the log, but for naming what an upgraded node removes.
                                    # podman and gateway_container are now [runtime.podman] podman
                                    # and gateway_name (see "Runtimes")
auto_reconcile = true               # set up the boundary at start and when what it fetches
                                    # changes; false leaves it to `tracon setup`
resource_prefix = "tracon"          # every runtime volume and container this node names starts
                                    # with it and a `-`: the shared harness state, the boundary
                                    # probes, each session's and check's own. Only for a second
                                    # node on the same container host (see "A scratch node"); set
                                    # it before that node first runs, since a change strands the
                                    # volumes the old one named. It may not begin with "tracon-"

[gateway]
allow_hosts = ['^api\.anthropic\.com$', '^api\.openai\.com$', '^chatgpt\.com$',
               '^auth\.openai\.com$']  # harness egress; subscription sign-in runs in the node
proxy_port = 8888
forward_port = 7421                 # the harness's way to the node: models, tools, and the
                                    # workspace's read-only `origin` (/git/<channel>/<owner>/<name>.git)
# harness_listen = "127.0.0.1:7421" # or a socket path; the platform default is right
# qa_proxy_port = 8890              # where a container reaches the node's per-client egress
                                    # proxy: preparation and sessions. Each presents its own
                                    # credentials; the name is from the retired QA browser
# egress_port = 7424                # where the node serves that proxy when harness_listen is a
                                    # TCP address; with a socket path it is a socket beside it.
                                    # A pod-hosted node's sandboxes reach it through their
                                    # tunnels, and its BuildKit daemon at the node pod's address

[session]
budget_tokens = 2000000             # per session
permission_timeout_secs = 900       # a harness's own unanswered ask is a deny
approval_expiry_secs = 86400        # a brokered call held for the operator expires unanswered
# harness_api_timeout_secs = 30     # a call the gateway forwards to a harness that takes longer is
                                    # recorded as unknown, and reconciled by asking the harness
# default_channel = "work"          # the channel the composer starts on; empty is no preference
claim_grace_secs = 60               # a review claim lapses this long after the client vanishes
suspend_published_after_secs = 1800 # a published session idle this long is suspended; 0 never
unattended_idle_secs = 300          # a session nobody started by hand, waiting on you this long, is suspended; 0 never
auth_wait_secs = 86400              # a session refused by an expired sign-in waits this long for a new one; 0 always
# worktree_root = "/private/tmp"    # on macOS; the system temp directory elsewhere

[runtime.podman]                    # a runtime this node runs its sandboxes on: a table each, named
driver = "podman"                   # after its driver (podman, apple, kubernetes or sprites), which driver
                                    # may say or leave out. None: the node runs no sandboxes (see
                                    # "Runtimes" below the block). Several: sessions try them in
                                    # the order [placement] order gives, else the order the tables
                                    # are declared in; one per driver. Every runtime's table says what a
                                    # sandbox gets with the same keys, read by the node whatever the
                                    # driver: memory and disk as sizes ("512M", "2G", binary units),
                                    # cpu as a number of CPUs, max_sessions as sessions at once,
                                    # max_checks, min_memory and max_memory. A key a runtime cannot
                                    # hold is refused at load; one its driver does not read is
                                    # named in the log and ignored. Everything else in the table is
                                    # the driver's. The spellings before them (apple limit and cpus,
                                    # and a Kubernetes session's memory_limit and cpu_request) are
                                    # rewritten at start, comments kept, the original kept as
                                    # node.toml.pre-limits, and still read for one release
# podman = ""                       # (under [runtime.podman]) the podman binary; empty: found on
                                    # PATH, then the usual install locations
# gateway_name = "tracon-gw"        # (under [runtime.podman]) the name a sandbox reaches the
                                    # gateways by, on its own loopback
# [runtime.apple]
# container = ""                    # Apple's container CLI; empty for /usr/local/bin/container
# max_sessions = 4                  # most sandboxes at once; unset for no limit of its own
# cpu = 4                           # each sandbox VM's whole CPUs and memory; unset or empty
# memory = ""                       # for container's defaults. No disk: a VM's is its image's
# build_timeout_secs = 1800         # how long one container build of a repository image may take
# max_checks = 2                    # (under [runtime.apple] and [runtime.podman]) the most check and
                                    # preparation sandboxes at once on this machine; one more waits
                                    # in the check line and starts when one ends. Never a refusal,
                                    # and never counted as stopping short of room. Default 2. The
                                    # machine's free memory is not measured: a Mac compresses and
                                    # swaps rather than putting a VM out, so sandboxes here are
                                    # bounded by max_sessions and max_checks, and each keeps its own
                                    # memory ceiling. reserve_memory, which held starts to the
                                    # available memory, is ignored with a line in the log
# min_memory = "1G"                 # (under [runtime.apple] and [runtime.podman]) the bounds of a
# max_memory = "8G"                 # repository's own figure ([[repo]] memory): one below
                                    # min_memory is raised to it, one above max_memory is refused at
                                    # load naming both keys. memory must lie between them. Unset: no bound
# [runtime.podman]                  # every harness, check and preparation runs under tracon-sandbox
                                    # from the harness bundle, over the sandbox protocol, with
                                    # --network none: its only route the protocol's socket, and the
                                    # MCP and model gateway, the allowlist proxy (served by the
                                    # node) and the per-client egress proxy tunnels to the node on
                                    # the gateway's ports. Workspaces and harness state are on the
                                    # sandbox's own disk, sent in at start and read back over the
                                    # protocol (exports live; the session's own state at each turn
                                    # end, every 60 s in a turn, at exit). Sandboxes run the stock
                                    # base ([sandbox] base_image), or a repository's image built
                                    # FROM ${TRACON_SANDBOX_BASE} (an `image` or another Dockerfile
                                    # is refused), as the base's user 65532, mapped to the node's own
                                    # (--userns=keep-id), with HOME=/home/harness; a repository's
                                    # prepare runs once and is snapshotted (podman commit). Each
                                    # [[service]] runs inside the session's sandbox. The
                                    # sandbox_protocol, sandbox_files, sandbox_tunnels,
                                    # sandbox_images and sandbox_services switches that chose this
                                    # are gone: one set to false is refused at load
# sandbox_init = false              # start tracon-sandbox under podman's --init, not as PID 1
# memory = "4G"                     # (under [runtime.podman]) each sandbox's --memory and --cpus;
# cpu = 2                           # unset for Podman's own. No disk: not every storage driver
                                    # holds one, so it is refused
# max_sessions = 4                  # (under [runtime.podman]) sessions at once; one more is full
# [sandbox]
# bundle = "/path/to/<version>/amd64" # the harness bundle (scripts/harness-bundle.sh --sandbox)
                                    # holding bin/tracon-sandbox, mounted read-only at /opt/tracon;
                                    # set at the node only. With no bundle, the node fetches its release's bundle into <state>/bundles,
                                    # checked against its .sha256 and manifest
# base_image = "ghcr.io/cosmicspork/tracon-sandbox-base:<version>" # pulled for this host's
                                    # architecture only and pinned by that platform's manifest
                                    # digest (asked of the registry; an image it cannot resolve is
                                    # pinned as the runtime holds it); a single-platform digest is
                                    # used as given;
                                    # a repository Dockerfile stands on it with
                                    # FROM ${TRACON_SANDBOX_BASE}
# release_url = "https://github.com/cosmicspork/tracon/releases/download" # where bundles come from
# resume_within_secs = 120          # how long a run over the sandbox protocol whose connection
                                    # dropped waits for its sandbox to redial (see "When a
                                    # sandbox's connection drops"); 0 ends the run with the
                                    # connection, as before resuming existed
# paused_secs = 3600                # a waiting session's sandbox is paused, everything in it
                                    # kept, where its runtime can (Podman), and released after
                                    # this long; 0 never pauses: released at once, as before
# paused_min_secs = 900             # a node short of room for a session it places releases the
                                    # sandbox paused longest, of those paused at least this
                                    # long, and only when that lets the session start; held to
                                    # paused_secs when larger
# [runtime.kubernetes]              # namespace (for sandbox pods; empty, the node pod's own),
                                    # state_mount (where the node's own claim is mounted),
                                    # gateway_host (the name a sandbox resolves to its loopback).
                                    # harness_image, state_claim, uid and harness_home configured
                                    # the harness pods, which were removed: ignored, with a line in
                                    # the log. Every sandbox runs as the base's user 65532
# start_timeout_secs = 900          # (under [runtime.kubernetes]) how long a pod may take to be
                                    # scheduled, pull its image and start before the run is given
                                    # up with the reason it was waiting. Only the start: a started
                                    # check or preparation runs until it ends or its own timeout
# unschedulable_grace_secs = 60     # (under [runtime.kubernetes]) how long a sandbox pod may stay
                                    # unschedulable before the node acts: a session's pod is placed
                                    # again with this runtime full, a check's or preparation's fails
                                    # with "could not be scheduled: <the scheduler's message>"
# image_pull_secrets = []           # (under [runtime.kubernetes]) Secrets sandbox pods pull with; empty
                                    # leaves them to the namespace's default service account
# shm_size = "1Gi"                  # (under [runtime.kubernetes]) memory-backed /dev/shm for browsers;
                                    # counts against the memory limit, so it must fit within it
# memory = "4G"                     # (under [runtime.kubernetes]) a session pod's memory limit (its
# cpu = 0.25                        # request lowered to it when below 1Gi), CPU request, and
# disk = "20G"                      # ephemeral-storage limit; resources.session's memory_limit or
                                    # cpu_request set as well is refused
# max_sessions = 4                  # (under [runtime.kubernetes]) sessions at once on this node's
                                    # own runtime; the cluster's room counts too
# [runtime.kubernetes.resources.session]   # a session's pod, past memory and cpu above;
# memory_request = "1Gi"            # [...resources.command] is a check's or a preparation's
                                    # (500m, 2Gi, 4Gi), [...resources.probe] a tool probe's (100m,
                                    # 128Mi, 512Mi, no /dev/shm).
                                    # Every pod renders its requests and memory limit, so a
# cpu_limit = "2"                   # LimitRange never fills them in; no CPU limit unless one is
                                    # set (cpu_limit). A limit below its request is refused at load
                                    # Each pod is labelled tracon.dev/kind (session, check, prepare,
                                    # probe) and tracon.dev/sizing (the table that sized it), plus
                                    # repo, channel, harness and phase where they apply
# [runtime.kubernetes.pool]         # the nodes sandbox pods run on, in place of the node pod's own
                                    # machine ("Sandbox pool"); left out, they stay beside it
# node_selector = { workload = "tracon-sandbox" } # labels a node must carry; the node adds
                                    # kubernetes.io/arch for its base's architecture
# tolerations = [{ key = "workload", value = "tracon-sandbox", effect = "NoSchedule" }]
                                    # the pool's taints; operator "Equal" (default) or "Exists"
# scale_up_grace_secs = 600         # how long a pod in the pool may stay unschedulable, from the
                                    # start, in place of unschedulable_grace_secs, so a pool at zero
                                    # has time to add a node; a NotTriggerScaleUp from the cluster
                                    # autoscaler still gives it up after unschedulable_grace_secs
# internal_cidrs = []               # (under [runtime.kubernetes]) address blocks the per-client
                                    # egress proxy refuses besides the private ones (RFC 1918,
                                    # 100.64.0.0/10, fc00::/7), which it always refuses in a
                                    # cluster: name a pod, service or node range that is public
                                    # (on a cloud, the nodes' and load balancers' public IPs),
                                    # and any NAT64 (64:ff9b::/96) or 6to4 (2002::/16) range the
                                    # cluster uses, since an IPv4 address inside one is not decoded
                                    # sandbox_protocol is always on: `false` is refused at load,
                                    # naming the way over ("As a Kubernetes pod"); `true` can go
# sandbox_port = 7426               # (under [runtime.kubernetes]) where sandboxes dial the node pod,
                                    # and where their init containers fetch the bundle
# [runtime.kubernetes.builder]      # build repository images on a cluster ("Images on Kubernetes");
                                    # left out, a pod-hosted node builds nothing
# addr = "tcp://buildkitd.tracon-build.svc:1234"  # BuildKit's mutual-TLS listener
# tls_dir = "/etc/tracon/buildkit"  # the client certificate: ca.crt, tls.crt, tls.key
# registry = "registry.example.com/<namespace>"  # host/namespace built images are pushed to
# docker_config = "/etc/tracon/registry"  # a directory holding config.json with the push credential
# timeout_secs = 2700               # one build's limit; left out, 45 minutes
# buildctl = "buildctl"             # the client to run; the node image carries one on PATH
# no_cache = false                  # true: build without BuildKit's cache, for a daemon shared with others
                                    # do_token_file, which DigitalOcean's registry took for removing
                                    # old images, is ignored with a line in the log
# [runtime.sprites]                 # Fly Sprites: each sandbox a Fly microVM, billed to your Fly
                                    # organization ("Fly Sprites" below the block)
# credential = "sprites"            # the node credential (kind env) whose TOKEN is the Sprites API
                                    # token; never the token itself. Resolved node-wide
# dial = "in"                       # "in": the node connects in to each sprite through the Sprites
                                    # API, and a sprite's network denies everything; "out": each
                                    # sprite dials the node at node_address or through the hub relay.
                                    # The four keys below are dial = "out"'s alone, refused with "in"
# node_address = "203.0.113.7:7443" # (dial = "out") what a sprite dials: a public IPv4 ip:port that
                                    # reaches listen (or, with relay, the hub relay listener's). Its
                                    # network policy allows this address alone, so never a name
# listen = "127.0.0.1:7443"         # (dial = "out") where the node takes its sprites' connections
# relay = false                     # (dial = "out") true: reach the node through the hub relay
                                    # ([mesh.sandbox_relay] on, with target = listen); with no
                                    # node_address, the hub's own URL (wss://<hub>/v0/relay/connect)
# server_name = ""                  # (dial = "out") SNI a sprite sends; empty: the relay's name for
                                    # this node with relay, else "tracon-node"
# image = ""                        # empty: the node's stock base ([sandbox] base_image); "sprites":
                                    # Sprites' own image (a token limited to a name prefix may not
                                    # choose one), whose image_identity is "provider" and which a
                                    # session reports as its image; or a public image by tag or
                                    # digest, never :latest
# spend_limit_usd = 5.0             # each sprite's monthly limit, set as it is made; a token that may
                                    # not set it (only an org admin's or an unrestricted one may)
                                    # fails every start. Unset: none of the node's own
# usd_per_hour = 0.1645             # what each sprite counts toward [spend] infra_usd_per_day an
                                    # hour, while it exists. Unset: its size at Fly's listed rates
                                    # ($0.0385 a CPU, $0.021875 a GB), the most it can cost running
# api = "https://api.sprites.dev"   # the API's base URL, for a stand-in
# memory = "4G"                     # (under [runtime.sprites]) a sprite's memory, in whole GB (rounded
                                    # up); Sprites bill it while the sprite runs. Unset: 4G
# cpu = 2                           # (under [runtime.sprites]) whole vCPUs, 1 to 16. Unset: 2
# max_sessions = 2                  # (under [runtime.sprites]) sessions at once there
# approved_images = []              # (under [sandbox]) digest-pinned project images preparation may
                                    # use besides the stock base
# harness_memory = "1G"             # (under [sandbox]) what a session's harness takes beside its
                                    # repository's figure: a session on a repository with
                                    # [[repo]] memory gets this plus the figure. Empty: 1G
# build = ["apt-get update && apt-get install -y --no-install-recommends just"]
                                    # (under [sandbox]) the node's tools image: root steps, one
                                    # `RUN` of `sh -ec` each, on the pinned stock base (or the
                                    # base_image you set), built as a repository's `build` steps
                                    # are, once for the node. Every repository's image (its
                                    # `build` steps or Dockerfile, FROM ${TRACON_SANDBOX_BASE})
                                    # and every session or check with no image of its own then
                                    # starts from it. Keyed on the base's digest, the steps and
                                    # `egress`: a change rebuilds it, and every repository image
                                    # and snapshot on it after. Built on first need or with
                                    # `tracon repo build --tools`; a failed step refuses sessions
                                    # and builds, naming the step and its exit status, until you
                                    # build it again. Empty: nothing between the base and a
                                    # repository, as before. Never from a repository, never sent
                                    # to other nodes
# egress = ["apt", "github"]        # (under [sandbox]) what those steps may reach, as a
                                    # [[repo]] egress: presets or literal hosts, HTTPS only

# [[repo]]                          # one repository's environment (also Settings → Channels → Repositories and
                                    # `tracon repo set`, which apply without a restart); everything but
                                    # `path` is optional and
                                    # falls back to the node-wide answer. Yours, never the repository's:
                                    # a candidate that could edit it could pick its own checks
# path = "github.com/owner/name"    # an absolute path is that repository's root, a relative one a path
                                    # suffix, so a managed clone is named without the clone root. The
                                    # first matching entry wins
# image = "localhost/toolchain@sha256:…"  # what its checks and preparation run in. Digest-pinned, always:
                                    # a check's evidence is keyed on the image identity the runtime
                                    # confirmed, and a tag is not an identity. A locally built image has
                                    # a digest too (`podman image inspect` reports `RepoDigests`); the
                                    # node refuses to start on a tag. Without one, the stock base,
                                    # which carries no project toolchain. Refused on every runtime,
                                    # since each runs every repository on the stock base: use `build`
                                    # steps and `prepare` (Settings → Channels → Repositories names each refusal)
# dockerfile = ".devcontainer/Dockerfile"  # in place of `image`: the node builds this from the
                                    # repository's default branch, pins what it built, and rebuilds
                                    # when the file or its context changes there. Refused unless
                                    # its first FROM is ${TRACON_SANDBOX_BASE}
# context = "."                     # the build context; left out, the Dockerfile's own directory
# build = ["apt-get update", "apt-get install -y --no-install-recommends php8.5-cli"]
                                    # in place of `image` and `dockerfile`: steps run as root, one
                                    # `RUN` each, on the pinned stock base ([sandbox] base_image),
                                    # or on the node's tools image when [sandbox] build is set,
                                    # into one image that ends as the base's user 65532 in /work.
                                    # They reach only `egress`, over HTTPS. Rebuilt when the base,
                                    # a step or the egress changes (see "Repository recipes on the
                                    # stock base"). Podman and Kubernetes build them with their
                                    # builder, caching each step; Apple, and any runtime with no
                                    # builder for them, runs them in turn in a sandbox it then
                                    # saves, every step again on each rebuild
# checks = ["just check"]           # the repository's required checks, the only ones there are:
                                    # with no entry, no `checks` key, or `checks = []`, none run,
                                    # and the review says why
# timeout_secs = 1800               # in place of [supervision] timeout_secs; covers preparation too
# prepare = ["bun install --frozen-lockfile"]  # run once before a run's checks, on a copy each check
                                    # is then copied from, with a cache writable and `egress` reachable;
                                    # and on a session's workspace before its harness starts.
                                    # The steps run in order in one sandbox, each under its own
                                    # `sh -lc`; the first that fails stops the rest
# egress = ["npm"]                  # what `prepare` and `build` may reach: crates, npm, pypi, packagist,
                                    # github, apt (the stock base's apt sources and Ubuntu's mirrors),
                                    # or a literal host name. Empty is no egress at all
# session_egress = true             # open `egress` to this repository's sessions too, so an agent can
                                    # add a dependency. Off by default: a session that can reach a host
                                    # that accepts uploads can upload to it
# prepare_credentials = ["nova"]    # broker credentials (kind `env`) whose environment is lent to the
                                    # default branch's preparation when the image is built, and to
                                    # nothing else. Needs `dockerfile` or `build`; each credential must also list
                                    # this repository, or a `group/**` above it, in its own `repos`
# service_volumes = ["postgres"]    # catalogue services whose data this repository keeps between
                                    # sessions: each gets a volume of its own, mounted writable at
                                    # /var/lib/tracon-services/<name> in every session's sandbox on every
                                    # runtime, and taken back when the sandbox ends, after its services
                                    # stop. A service not named starts empty in each session. Only the
                                    # operator resets one (Settings → Nodes → Service data,
                                    # `tracon repo reset-volume`); a sweep removes it with the
                                    # repository's data once no entry names the repository
# also_read = ["github.com/owner/lib"] # other repositories a session on this one reads: each is
                                    # copied from the node's clone at its default branch into
                                    # /repos/<name> in the sandbox, mounted read-only. The default for
                                    # sessions here; a start's `also_read` replaces it. The channel must
                                    # hold a forge credential that can clone each one
# needs_memory = "6G"               # what a session here needs: a runtime that gives less is
# needs_cpu = 2                     # refused for it with its figure and the key that sets it, and a
                                    # start that chose none goes to one that fits. Left out, nothing
                                    # is assumed
# memory = "2G"                     # the memory one run of this repository's own suite needs. On
                                    # Apple and Podman its checks get this and its sessions this plus
                                    # [sandbox] harness_memory, in place of the runtime's memory, so a
                                    # session's sandbox is made with 3G here and each check's with
                                    # 2G; nothing waits for that memory to be free. Raised to the runtime's
                                    # min_memory, refused above its max_memory, raised again by
                                    # [placement] require.memory. Left out, the runtime's memory sizes
                                    # both, as before. needs_memory stays a floor a runtime must meet.
                                    # On Kubernetes its check pods' memory limit is this, and its
                                    # session pods' this plus harness_memory, capped by
                                    # [runtime.kubernetes.resources.session] memory_limit
                                    # repo_setup_try suggests one from what its checks used

# [upstreams]                       # credentials the node attaches to requests for one declared host,
                                    # so the client never holds them (see "Attaching a credential
                                    # instead of lending it")
# preparation = "env"               # how prepare_credentials reach the warm-up: "env" lends their
                                    # environment, "attach" lends nothing and attaches each through
                                    # its [[upstreams.host]]
# [[upstreams.host]]
# host = "nova.laravel.com"         # exactly this host, reached over the node's own TLS on 443
# credential = "nova"               # a broker credential of kind `env`
# attach = "composer"               # "basic" (username, password), "header" (header, value), or
                                    # "composer" (its COMPOSER_AUTH entry for the host); values name
                                    # the credential's variables as ${NAME}, never a secret itself
# sessions = false                  # attach it for sessions too, in channels the credential is bound to

# [placement]                       # what each channel and repository requires of the node's own
                                    # runtimes, and the order they are tried in. Decided as each
                                    # session starts once a requirement or a limit is set, or the
                                    # node declares several runtimes; the session's log says where
                                    # it runs and why. A session no runtime can take (unverified,
                                    # full, or short of what is required) is refused with why,
                                    # naming the runtime it waits for. A start that names its
                                    # runtime (`execute_on`, `--runs-on`) runs there or is refused
                                    # the same way. Checks never run on a runtime their channel or
                                    # repository's `require` rules out: they wait in the node's
                                    # check queue, and are held after three tries.
                                    # Sessions on each runtime at once are its table's
                                    # max_sessions; one more is full there.
# order = ["podman", "kubernetes"]  # the node's runtimes, first first: a session runs on the first
                                    # that is verified, has room and meets what it requires, and
                                    # overflows to the next. Every session one could run finding
                                    # each full, it waits for the first of those. Left out, the
                                    # order the [runtime.*] tables are declared in. Refused at load:
                                    # a name no table declares, a declared runtime left out, a
                                    # name twice. A channel's or a repository's own order (the same
                                    # key under it, held to the same rules) is tried in its place
                                    # `digitalocean` here and `forbid_digitalocean` under a channel
                                    # or repository, from when DigitalOcean sandboxes could take a
                                    # session, are ignored with a line in the log
# [placement.channel.acme]          # one channel's requirements
# order = ["kubernetes", "podman"]  # its sessions' order, in place of the node's
# [placement.channel.acme.require]  # the same keys as [placement.repo.require], for every
                                    # repository on the channel
# route = ["node-only"]             # e.g. the sandbox reaches nothing but the node,
# dns = ["none", "node"]            # and no resolver carries names out
# [[placement.repo]]                # one repository's, matched as a [[repo]] path is
# path = "github.com/acme/site"
# order = ["podman", "kubernetes"]  # its sessions' order, before its channel's and the node's
# [placement.repo.require]          # each capability's accepted values; left out, any. Where a
                                    # channel and a repository both speak, the stricter wins
# tier = ["microvm"]                # container | microvm
# route = ["node-only"]             # node-only | unverified
# dns = ["none", "node"]            # none | node | provider-open
# privilege = ["unprivileged"]      # unprivileged | root-in-vm (asked only of a container)
# runtime_socket = ["absent"]       # absent | present
# image_identity = ["exact"]        # exact | derived | provider (the runtime's own image, not one
                                    # the node named)
# memory = "4Gi"                    # not a capability but a floor: the least memory each sandbox
                                    # is made with, as a Kubernetes quantity ("4Gi", not "4GiB").
                                    # The larger of channel's and repository's wins. On Apple
                                    # and Podman it raises a sandbox's memory; it never refuses a
                                    # provider
                                    # `client` under a channel or repository entry, true or
                                    # false, is refused at load: write its require table's
                                    # route = ["node-only"] and dns = ["none", "node"] in its
                                    # place, or delete a client = false

                                    # [digitalocean] and [digitalocean.templates], which configured
                                    # DigitalOcean sandboxes and their templates, are ignored with a
                                    # line in the log: those sandboxes were removed

# [[service]]                       # something a session may start in its sandbox by name
                                    # (`service_start`), never by path or command. The sandbox's
                                    # supervisor runs it on the sandbox's loopback: reached on its
                                    # 127.0.0.1, reaching only what the session does, stopped with the
                                    # session's sandbox. The policy bundle decides each by `name`; the
                                    # shipped one runs `browser` unattended and asks about any other
# name = "browser"
# bundle = "release"                # required: what is at /opt/tracon-services/<name>, read-only, in
                                    # every sandbox (mounted on Podman and Apple; on Kubernetes a
                                    # session's pod copies it in from the node, "As a Kubernetes
                                    # pod"). A port one of the sandbox's tunnels listens on is
                                    # refused at service_start. An entry with only an `image`, which
                                    # ran as a container beside the sandbox, is refused at load; an
                                    # `image` beside a bundle is ignored, with a line in the log.
                                    # "release", on `browser` only: the browser bundle of the node's
                                    # own release (tracon-browser-<chrome>-<arch>.tar.gz, <chrome> the
                                    # headless-shell containers/browser/Containerfile pins), which the
                                    # node fetches from [sandbox] release_url when it sets up its
                                    # boundary, checks against its .sha256 and manifest, and keeps in
                                    # <state>/bundles/browser/<chrome>/<arch>, removing other Chromes.
                                    # Otherwise an absolute path to a directory of binaries for this
                                    # host (one <version>/<arch> of scripts/browser-bundle.sh, say, or
                                    # of scripts/database-bundle.sh for `postgres` on 5432 and `redis`
                                    # on 6379, whose `run` keeps its data in $TRACON_SERVICE_DATA when
                                    # the repository keeps it: see `service_volumes` under [[repo]]).
                                    # Set at the node only
# command = []                      # arguments after `run`
# port = 9222                       # where the session reaches it
# ready = "/json/version"           # an HTTP path answering 2xx once ready; left out, a TCP connect
# timeout_secs = 60                 # how long each start may take to answer before the supervisor
                                    # counts it failed
# run = []                          # what to start; default /opt/tracon-services/<name>/run,
                                    # followed by `command`
# env = {}                          # environment added to the sandbox's own, and
                                    # TRACON_SERVICE_DATA=/var/lib/tracon-services/<name>, which exists
                                    # only when the session's repository keeps the service's data
# restart = "on-failure"            # "never", "on-failure" or "always"; a restart is not a failure

# [[mcp_server]]                    # an MCP server outside the node (streamable HTTP), or one the
                                    # node starts itself (stdio, `command`). Sessions see its tools on
                                    # the node's own MCP endpoint as `<name>__<tool>`, deferred behind
                                    # tool search like the node's other tools; only the node speaks to
                                    # the server. Applies without a restart
# name = "linear"                   # 1-24 lowercase letters, digits or '-'
# url = "https://mcp.linear.app/mcp"  # give url or command, never both
# command = "/usr/local/bin/example-mcp"  # in place of url: a program speaking MCP over
                                    # stdio (newline-delimited JSON-RPC, 2025-06-18), held to the rules
                                    # for a program the node runs, checked again at every start; never a
                                    # shell, an interpreter or a package runner (npx, uvx), by name or by
                                    # link. One process per channel, started on the first call (or a
                                    # tools/list with no fresh listing), in a private directory that is
                                    # its HOME, TMPDIR and working directory, with no environment but
                                    # PATH, LANG and the credential's fields. It is stopped when the
                                    # channel's binding for the credential changes or is revoked, and
                                    # started again on the next call; one that exits is too, and a
                                    # start that fails backs off. It must answer initialize within 30s.
                                    # Its requests to the node (sampling, roots, elicitation) are
                                    # answered method-not-found; tools/list_changed relists it. What it
                                    # writes to stderr (the last 64 KiB, the credential's values
                                    # replaced) is shown in Settings and the log when it fails to start
                                    # or exits, and never to an agent
# args = ["-c", "/home/me/.config/example-mcp/config.toml", "serve"]  # the command's arguments, fixed
# idle_timeout_secs = 900           # with command: how long it may sit idle before it is stopped
# channels = ["personal"]           # who is offered its tools; empty means nobody
# credential = "linear"             # a broker credential whose TOKEN is sent as
                                    # `Authorization: Bearer <TOKEN>`; bound to the calling channel too.
                                    # With command, an env credential whose every field is the
                                    # process's environment
# header = "X-Api-Key"              # send TOKEN as it is in this header instead (url only)
# allow = ["list_*", "get_*"]       # by the server's own tool names, `*` a wildcard: run unattended
                                    # unless a signed policy rule denies them (and the bundle is valid)
# ask = ["get_secret"]              # always put to the operator, with the exact arguments
# deny = ["delete_*"]               # refused. Deny wins over ask, ask over allow; a tool no list names
                                    # is asked unless a policy rule allows `<name>__<tool>` by name
# timeout_secs = 60                 # how long one call may take
# remote = false                    # true also offers its tools to agents through a `[remote]` gateway,
                                    # on the channels above, decided by the same lists and policy

# [[provider_cli]]                  # a provider's command-line tool the node runs on its own host for
                                    # an agent (`provider_cli_run`), which names only the tool and its
                                    # arguments. Applies without a restart
# name = "aws"                      # 1-24 lowercase letters, digits or '-'
# binary = "/usr/local/bin/aws"     # an absolute path or a bare name on the node's PATH, held to the
                                    # rules for a program the node runs (checked again before every
                                    # run); never a shell or an interpreter, by name or by link
# credential = "aws-ops"            # a broker credential of kind `env`, bound to the calling channel
                                    # too: its variables are the program's environment, never its
                                    # arguments. Left out, it runs with no credential
# channels = ["ops"]                # who is offered it; empty means nobody
# allow = ["s3 ls", "cloudfront create-invalidation"]  # argument prefixes, word by word: a run that
                                    # begins with one is decided by the signed policy and its grants
                                    # like any tool call; any other run is put to the operator. A
                                    # signed denial refuses either way. Prefixes are matched against
                                    # the agent's arguments only, after `args`
# timeout_secs = 120                # how long one run may take before it is killed
# args = ["--config=/etc/x.toml"]   # fixed arguments put before the agent's (operator config, held
                                    # to config validation only). `{cred.FIELD}` is that field of the
                                    # credential and `{file.FIELD}` the path of its credential_files
                                    # entry, filled in at spawn; cards and logs show them unexpanded.
                                    # The same text in an agent's argument is passed as written
# credential_files = { PASS = "auth/pass" }  # write the credential's field to <run home>/auth/pass
                                    # (0600) before the run, gone with the run's home: for a program
                                    # that reads a password or config from a file (netrc, mbsync's
                                    # PassCmd, msmtp's passwordeval). A relative path that stays inside
# deny_args = ["-c", "--config", "--log-file"]  # options an agent may never pass, refused before
                                    # anything is asked, `--` or not. `-c` matches any single-dash
                                    # argument holding the letter c (`-cFILE`, `-xc`; over-matches on
                                    # purpose: `-cats` too); `--config` matches `--config`,
                                    # `--config=…` and every prefix getopt_long takes (`--conf`). It is
                                    # a denylist: `allow` says how a run begins, not what follows, so
                                    # review the program's global options for anything that loads a
                                    # config, plugin or hook, names a file to write, or changes the
                                    # endpoint, and deny those
# output_max_bytes = 67108864       # the most of each stream kept in its file (default 64 MiB). Each
                                    # stream is written whole, the credential's values replaced, to
                                    # `.tracon/output/<run>/stdout`/`stderr` in a session's workspace
                                    # (ignored by Git) or, for external harnesses,
                                    # $XDG_RUNTIME_DIR/tracon/external/<channel>/output/<run>/ (0700/0600,
                                    # pruned after 24 hours; with no XDG_RUNTIME_DIR the result says
                                    # the rest was not kept). The result shows each stream's first
                                    # 32 KiB, and a cut stream's path, bytes, lines and SHA-256. Only
                                    # the credential's values are redacted: a secret the program prints
                                    # itself (`gh auth token`) reaches the agent, so leave such commands
                                    # off `allow` and every run of them is asked

# [plugins]
# owners = ["cosmicspork"]          # GitHub owners whose releases `tracon plugin add` may install;
                                    # changed at the node only. A local archive is not held to it

# [[plugin]]                        # your settings for an installed plugin, by name; may come before
                                    # the install
# name = "sql-review"
# idle_timeout_secs = 900           # how long it may sit idle before it is stopped; 0 is the default
# timeout_secs = 60                 # how long one call may take; 0 is the default (60)
# allow = ["query"]                 # by the plugin's own tool names, as [[mcp_server]]'s lists
# ask = []
# deny = ["drop_*"]
# require_preview = true            # Allow on its cards needs the plugin's preview of the call as it
                                    # would run to have been shown; false allows without one
                                    # (for a plugin with no previews). Reject is always open
# channels = ["personal"]           # where it is offered and run, within what its credentials allow;
                                    # unset is every such channel, [] is none. Elsewhere its tools are
                                    # not listed, calls, pages, previews and format conversions are
                                    # refused, and no process starts. Applies without a restart; a
                                    # process already running on a channel dropped from it stops when idle

[providers.anthropic]               # anthropic, openai and openai-codex are built in; add others the same way
credential = "anthropic"
upstream = "https://api.anthropic.com"
shape = "anthropic"                 # or "openai", "openai-codex"; the shape also fixes which
                                    # methods and paths the gateway will lend the credential to:
                                    # inference, token counting, embeddings and the models list,
                                    # never the provider account behind the key
# login = "anthropic"               # the subscription sign-in the node runs: "anthropic", or "openai" for ChatGPT/Codex;
                                    # a sign-in per set of channels is held under `credential`, and
                                    # each further one under `<credential>@<channel>`
# discover = true                   # list the provider's own models (on by default): fetched per sign-in,
                                    # each with its own credential, so a channel is offered and allowed
                                    # only what its sign-in lists; through the
                                    # node's gateway with its probe token on start, a sign-in, a save of
                                    # the provider, Settings' "List again" and every 24 hours, and kept
                                    # as node data (never written here, never replicated). anthropic:
                                    # active models, and deprecated ones until they retire; openai-codex:
                                    # the listed models the API serves; openai: every entry (llama.cpp's
                                    # running --ctx-size as the context); embedding models are kept
                                    # for search and offered to no session.
                                    # A failed listing keeps the last good list. false: `models` only
# models = [                        # with discovery, overrides by id (only the fields set), models the
#   { id = "claude-opus-5-5", name = "Opus", context = 200000 },   # provider does not list, and
#   { id = "claude-haiku-5-5", hidden = true },                    # `hidden` ones left out of the picker;
#   { id = "bge-m3", min_similarity = 0.45, embed_context_tokens = 2048 },  # an embedding model
#   # parallel_tools = false, reasoning_effort = "high": read by the native harness only (parallel is on
#   # by default). An effort the provider does not list for the model is refused at the save; one it
#   # stops listing is launched as the nearest it supports, and the node logs it
# ]                                 # without discovery (or before the first listing), exactly what is
                                    # offered; a built-in provider with no `models` key falls back on the
                                    # current generation until it is listed, and `models = []` declares
                                    # none on purpose. `output`, `reasoning` and
                                    # `attachment` were removed (#1318): read by nothing, they are taken
                                    # out of node.toml on start, the original kept as node.toml.pre-models
# [providers.anthropic.price]
# input_per_mtok = 3.0
# output_per_mtok = 15.0

# [providers.llama-cpp]             # a model server of your own: llama.cpp, Ollama, LM Studio
# credential = "llama-cpp"          # one with no key still names a credential, whose channels are
#                                   # the ones that may use it; any key does, as the server ignores it
# upstream = "http://127.0.0.1:9931"  # without /v1: the gateway adds it to every path. Its host also
#                                   # has to be in [gateway] allow_hosts
# shape = "openai"

[publish]                           # the binaries the node runs to publish an approved review
gh = "gh"                           # the node image carries pinned gh and glab releases on PATH
glab = "glab"                       # (gh 2.49 or later, as `gh attestation verify` needs); a node
git = "git"                         # on a host runs whichever its service's PATH finds
forge_timeout_secs = 15             # how long one gh or glab call may run
commits = "squash"                  # one commit of the reviewed tree; "keep" pushes the agent's commits
warn_direct = true                  # warn when a review pushes straight to its base, no change opened
# [publish.style]                   # every rule off unless set; a repository entry may carry its own
# conventional = true               # type(scope): subject, types from `types` or the usual set
# imperative = true                 # "add", not "added" or "adds"
# max_subject = 72
# kebab_branch = true               # feat/lowercase-words
# no_ticket_keys = true             # no PROJ-123 in the subject or branch

[github.dispatch]                   # the workflows run_dispatch may start, by repository; none unless listed
# "owner/name" = ["renovate.yaml"]  # file names in .github/workflows; read at startup

[mesh]
# hub_url = "https://hub.example.com"   # set by tracon mesh init / enroll
heartbeat_secs = 60                 # a hello when something changed; snapshots every 10th; the member list every 5th
poll_secs = 30
command_timeout_secs = 15
# stream_open_timeout_secs = 30     # an owner stream that has not answered its open is closed, never re-sent
# stream_idle_secs = 120            # a stream with no frame this long is closed by either end
# stream_max_body_bytes = 8388608   # the largest request body a stream carries to an owner (8 MiB)
# stream_max_response_bytes = 268435456  # the largest response it carries back, an event stream included (256 MiB)
# stream_max_concurrent = 16        # owner streams this node may have open at once
# renew_credentials = true          # on an always-on node: renew shared subscription sign-ins first
# home = true                       # be the mesh's home: serve the hub's routes from this node, so the
                                    # mesh needs no separate hub; members point hub_url at home_listen,
                                    # and this node dials it itself when hub_url is unset
# home_listen = "127.0.0.1:7430"    # only the hub's routes (/v0/*, /health); the interface and /api are refused
# home_url = "https://mesh.example.org"  # where members reach home; named in this node's invitations
# home_headers = { "CF-Access-Client-Id" = "cf-id", "CF-Access-Client-Secret" = "cf-secret" }
                                    # sent with every request to the hub, each the TOKEN of the broker
                                    # credential named, for an access proxy that wants a service token;
                                    # the node's signature still authorises the request
# home_relay_domain = "relay.example.org"  # the sandbox relay through home (WebSocket on home_listen); off unset
# home_relay_listen = "0.0.0.0:443" # also a raw TLS relay listener; needs home_relay_domain
# home_retain_days = 14             # days of frames home keeps per channel

[mesh.sandbox_relay]                # reached by remote sandboxes through the hub; off unless enabled.
                                    # They dial the hub's relay listener, or its own URL as a WebSocket;
                                    # either way the TLS inside is theirs to this node. No runtime in
                                    # this release makes such sandboxes; the relay is kept for one
# enabled = true
# target = "127.0.0.1:7443"         # the local sandbox listener the hub's relayed TLS is bridged to
# max_streams = 16

[memory]
promote_at = "02:00"                # the nightly promotion batch

[supervision]                       # required checks themselves are each [[repo]] entry's `checks`;
                                    # a retired `checks` key here is ignored, with a warning at load
timeout_secs = 900                  # the default for an entry that sets none
# max_snapshot_bytes = 536870912    # the largest Git snapshot imported for one check run (512 MiB)
# dependency_inputs = {}            # named identities of inputs a check depends on ("node" = "22.11");
                                    # changing one deliberately invalidates reuse of a check's result

[work]
default_priority = 2                # what a new item gets when nobody says
# [[work.priority]]                 # the named levels people pick from; set, the list replaces the default
# name = "Urgent"                   # one whole (Urgent 4, Priority 3, Planned 2, Backlog 1)
# value = 4

# [spend]                           # what infrastructure may cost: searches (`web_search`, each
                                    # at [search] usd_per_search) and sandboxes on billed runtimes
                                    # (Fly Sprites, each at runtime.sprites.usd_per_hour)
# infra_usd_per_day = 10.0          # US dollars per local day; once reached, no search is sent and
                                    # no session is placed on a billed runtime until the day turns.
                                    # Unset or 0: no limit

# [search]                          # web_search; unset or no provider: the tool is not offered.
                                    # One provider, never a fallback: a failed search fails and says why.
                                    # Offered on every channel, to sessions and external harnesses
# provider = "kagi"                 # "kagi" | "duckduckgo"
# credential = "kagi"               # broker credential (kind env) holding TOKEN; kagi needs one,
                                    # duckduckgo none. Resolved node-wide, with no channel binding
# endpoint = "https://kagi.com/api/v1/search"  # override the provider's URL (a proxy or a test
                                    # server); left out, the provider's own
# max_results = 10                  # results when the call names none; at most 20
# timeout_secs = 30                 # one search, end to end; 0 takes the default
# usd_per_search = 0.025            # what one search costs, counted toward [spend] infra_usd_per_day:
                                    # required for kagi (your Kagi API price), 0 for duckduckgo.
                                    # Each search records the price it was counted at

[review]
max_diff_lines = 10000              # added lines (removed ones do not count, though the whole diff is held to
                                    # ten times this); a bigger submission is refused before any check runs.
                                    # An update to an open change counts only what it adds to the change's branch
max_files = 200
generated_details = false           # a description an approval sends opens with words you write; the agent's
                                    # text follows, collapsed under "Generated details"

[notify]
# contact = "mailto:you@example.com"    # what a push service may write to about this sender; falls back to [auth] public_origin

[auth]
# public_origin = "https://tracon.example.org"  # where remote browsers reach this node; https: on a domain name (http: for localhost)

[external]                          # a harness you run yourself, using this node's tools; off unless enabled
enabled = false
repo_roots = ["~/src"]              # a worktree put up for review must belong to a repository under one of these
check_run = false                   # true: offer the check_run tool, which runs the repository's checks or one
                                    # command in its image on the node's own copy of the commit and hands back
                                    # their output, attached to nothing; needs a [[repo]] entry. A run longer than
                                    # the call's wait returns a run_id, fetched with check_run_status (or stopped
                                    # with check_run_cancel). Nothing else
check_submissions = false           # true: run the required checks behind each submission, as evidence for the
                                    # reviewer (a failed one shows on the card and never refuses the submission),
                                    # and make `auto` the external review trigger where a channel sets none.
                                    # Off, a reviewer started on an external submission runs them first and waits
                                    # for them (none with no [[repo]] entry: the card says why, and it reads the diff)
                                    # run_containers (0.60) is still read, with a warning, as setting both; a new key
                                    # set beside it wins for that key. run_checks before it likewise

[remote]                            # agents off this host, through agentgateway; off unless enabled
# enabled = false                   # (docs/guides/remote-agents.md)
# listen = "127.0.0.1:7427"         # its own listener: /mcp/remote/{channel} and /health only; on the pod
                                    # network in a cluster, behind a NetworkPolicy admitting the gateway.
                                    # Refused on another listener's port, [runtime.kubernetes] sandbox_port
                                    # (7426) included on a Kubernetes node
# [[remote.gateway]]                # one agentgateway whose ES256 token says who its agents are
# name = "homelab"                  # [a-z0-9-], unique: the first part of each agent's lane
# issuer = "agentgateway-homelab"   # the iss it signs (unique across gateways)
# audience = "tracon-remote"        # the aud it signs
# public_key = "~/.config/tracon/secrets/remote/homelab.pem"  # its P-256 public key, SPKI PEM, read at load
# channels = ["personal"]           # required: the channels its agents may call; no wildcard
# subjects = []                     # empty: any sub it signs; else only these
# max_ttl_secs = 300                # exp - iat may not be more; at most 3600

[docs]
# export_dir = "~/notes"            # Markdown only: <slug>.md, archived ones under archive/;
                                    # the node's export area, or a directory holding a
                                    # .tracon-export file you created (the path guard)
export_channel = ""                 # empty: [session] default_channel
export_every_secs = 1800            # at startup, then this often (at least 60)
preview_listen = "127.0.0.1:7422"   # isolated HTML capability origin
# preview_url = "https://preview.example.com" # public origin when a reverse proxy terminates TLS

# Document kinds: a slug's prefix files it (`runbook-deploy` is a runbook). Written
# out, the list replaces the default one whole: guide, ref, architecture, proposal,
# and the working notes repo, note, meeting and inbox.
# [[docs.kind]]
# prefix = "runbook"                # lowercase letters and digits
# label = "Runbook"                 # what the Documents screen calls it
# description = "how to run something here"   # what doc_write tells an agent it is for
# working_note = false              # true: the shipped policy writes it unasked

# [gc]                              # tracon gc --apply on a timer; off unless every_secs is set
# every_secs = 86400                # 0 or unset: off; less than 3600 is 3600
# archive_ended_after_secs = 86400  # archive this node's ended sessions untouched this long
                                    # first; unset: free only what is archived already
# caches = false                    # true: dependency caches too, as tracon gc --caches
# builder = false                   # true: the image builder's cache too, as tracon gc --builder;
                                    # off because the builder may be shared with your own builds

# [metrics]                         # a Prometheus scrape target, GET /metrics; unset, nothing listens
# listen = "127.0.0.1:7425"         # unauthenticated and read-only: loopback on a host; "0.0.0.0:7425"
                                    # only in a pod behind a NetworkPolicy that admits the scraper alone.
                                    # A port another listener of the node has is refused at load

[embed]                             # semantic search; off unless enabled
enabled = false
base_url = "http://127.0.0.1:8080"  # an OpenAI-shaped /v1/embeddings
model = "bge-m3"
dim = 1024                          # must match the model; changing it, or model, embeds everything again
# api_key_file = "<home>/.config/tracon/secrets/llama-server.key"  # only under secrets/ or /etc/tracon
# provider = "openai"               # instead of base_url: an `openai`-shaped [providers] entry, through the
                                    # gateway (no other shape has /v1/embeddings). Each channel's text goes
                                    # on that channel's own sign-in and counts toward its daily limit
batch = 16
timeout_secs = 60
min_similarity = 0.45               # cosine floor for a semantic match; model-dependent
context_tokens = 2048               # tokens one input may hold: --ctx-size / --parallel, at most --ubatch-size
```

## Runtimes

A runtime exists only where a `[runtime.<name>]` table declares it. The table is named
after its driver: `[runtime.podman]` (rootless Podman on Linux), `[runtime.apple]`
(Apple Containerization on a Mac) or `[runtime.kubernetes]` (sandbox pods, for a node
that runs as a pod). `driver = "<name>"` may say so or be left out. In this release a
table must be named after its driver: a session records the runtime it ran on by that
name (`runs_on`), a schedule names one with `execute_on`, peers advertise them, and check
evidence is keyed on them, so `[runtime.laptop]` with `driver = "podman"` is refused at
load, naming `[runtime.podman]`. Whether this machine can run the runtime is the driver's
to say: `[runtime.podman]` on a Mac is refused with the way over to `[runtime.apple]`.

**Several runtimes.** A node may declare more than one table, one per driver: Podman for
the machine's own sandboxes and Kubernetes for a cluster's, say. Each keeps its own
`max_sessions`, `max_checks` and memory figures. A session tries them in the order
`[placement] order` gives (a repository's own `order` first, then its channel's), or, left
out, the order the tables are declared in, so a node with one table writes nothing:

```toml
[runtime.podman]
max_sessions = 3

[runtime.kubernetes]
max_sessions = 6

[placement]
order = ["podman", "kubernetes"]   # Podman first, then overflow
```

It runs on the first that is verified, has room and meets what its channel and repository
require, and overflows to the next where one is full, short of measured room, unverified
or short of a requirement. Where every runtime that could run it is full, it is refused and
its `placement` event names the first of them (`waits_for`), not whichever frees first.
`--runs-on` and a schedule's `execute_on` name one runtime and skip the order. Each
runtime's boundary is checked, set up and swept on its own: the node runs sessions while
any of its runtimes passes, Settings › Nodes and the node's hello show each runtime ready or
not with why, and `tracon check-boundary` prints each check under the runtime it checked
and fails while any runtime fails. A session's workspace, snapshots and follow-up work stay
on the runtime it ran on (`runs_on`); a session carried on on another runtime takes its
workspace with it. A review's checks run on its session's runtime; checks for no session
run on the first in the order that is verified and meets the requirements, and wait in that
runtime's own line, held to its `max_checks`. A repository's `memory` is held to every
runtime's `max_memory`, since its sessions may be placed on any of them.

**Fly Sprites.** `[runtime.sprites]` runs each sandbox as a sprite: a Firecracker microVM
of Fly's, made through the Sprites API and billed to your Fly organization. It runs nothing
on this machine, so it is never the machine's own runtime and `tracon setup` never declares
it; declare it beside a local runtime to overflow there (`order = ["podman", "sprites"]`),
or alone. What it needs:

- **The API token, as a node credential.** Never in `node.toml`. Make a token in Fly
  (one limited to a name prefix is enough: the node names its sprites
  `<resource_prefix>-<first 8 of node id>-…`, so with the default prefix limit it to
  `tracon-`), then import it in a file like this, `chmod 600`, and set `credential` to its
  name:

  ```
  [credentials.sprites]
  [credentials.sprites.env]
  TOKEN = "…"
  ```

  `tracon credential import <file>`. The node reads it from its store for each call and
  sends it to the API's host only; it is in no log, error or event. A token limited to a
  name prefix may not choose an image or set a spend limit (Fly refuses both): set
  `image = "sprites"` to run Sprites' own Ubuntu image, and leave `spend_limit_usd` out.
  Its sessions then report that image, its `image_identity` is `provider`, so a
  requirement of `image_identity = ["exact"]` passes it over, and the node pins the
  sandbox base without asking a registry for it.
- **Which way the connection goes: `dial`.** With `dial = "in"`, the default, the node
  opens every connection: it runs `tracon-sandbox relay` in the sprite through the API's
  WebSocket exec, with the token in that request's header and nowhere else, and the
  supervisor listens on a socket in the sprite. Nothing is forwarded to this machine and
  it listens for nothing, so `listen`, `node_address`, `server_name` and `relay` are
  refused at load beside it, and no `/etc/hosts` line is written. `[mesh.sandbox_relay]`
  is the mesh's own setting and is left alone; dialling in, sprites do not use it. Each
  open connection holds one of a sprite's exec slots and keeps it awake, and one the node
  loses is killed through the API rather than left running. With `dial = "out"` a sprite
  dials the node: at `node_address`, a public IPv4 address forwarded to `listen`, or
  through the hub relay with `relay = true`. Neither set, the runtime is not verified and
  its check names `runtime.sprites.node_address`. Through the relay alone a sprite's
  policy allows the hub's addresses, which a hub behind a CDN shares with every other site
  there, so its `route` is `unverified`: personal work still runs there, but
  `require.route = ["node-only"]` passes it over; with a `node_address` of the node's own
  it is `node-only`. Through the relay only the serving node holds the stream, so `tracon
  check-boundary` asks it and `tracon sandbox probe` does not make sprites
  (`check-boundary --deep` makes a probe sprite and removes it). Dialling in, both run
  from the CLI as on any runtime.
- **The harness bundle.** Dialling in, a sprite closed to everything reaches nothing,
  the release included. Where the node gives its sprites this release's own bundle (no
  `[sandbox] bundle`, and the node is a published release's build, not an unreleased one
  carrying the last release's version), a new sprite fetches the release's linux/amd64
  archive from `[sandbox] release_url` itself, as root, just before its policy is set,
  while nothing of the node's is in it: that fetch is all that runs then, and it keeps the
  archive only if it matches the digest the node read from the release's `.sha256`. Once
  the deny rule reads back, a root script checks the archive against that digest again and
  only then unpacks it to `/opt/tracon`, owned by root and read-only to the sprite's user.
  Otherwise, or where the fetch fails or the archive does not match, the node writes its
  own linux/amd64 bundle in through the API's file writes, in parts, as root, after the
  deny rule reads back, and logs a line saying why; an install script run as root joins
  the parts, checks them against the digest the node took as it packed them, and only then
  unpacks them. Either way nothing from the bundle runs before its digest is checked in the
  closed sprite. The node's bundle is `[sandbox] bundle` when it names a linux/amd64 one
  (another architecture is refused, naming it), else this release's, fetched into the
  node's state directory and checked as the node checks its own, whatever this machine
  runs on. Fetched by the sprite, a cold start takes about as long as dialling out; written
  in, the upload from this machine adds to it. With `dial = "out"` a sprite fetches the
  release's bundle from `[sandbox] release_url` itself and checks it against the digest the
  node read from the release's `.sha256`, and `[sandbox] bundle` is refused.

- **What it may cost.** Sprites bill your Fly organization. Each sprite the node makes is
  recorded from its start until it is removed (or found gone) at `usd_per_hour`, by default
  its size at Fly's listed rates, which is the most it can cost while it runs (Fly bills
  what is used, and a suspended sprite's compute nothing). That counts toward `[spend]
  infra_usd_per_day` with the day's searches: once the day reaches it, placement passes
  Sprites over (the next runtime in the order takes the session, or it waits for room
  there), a session started with `--runs-on sprites` is refused with the spend's reason,
  and checks do not start there, until the day turns. The deep check's probe sprite is not
  counted.

Each sprite is made with auto-idle off (the node decides when it sleeps), sized from
`memory` and `cpu`, and closed before anything secret goes in: its network policy is set
and read back, and it is checked for a container runtime's socket, before the run's
one-time token is written into it and `tracon-sandbox` is started as a sprite service.
Dialling in, the policy is one rule denying every domain (a sprite whose list of rules is
empty reaches everything, so the node never sets one), set once the sprite has fetched
this release's archive (or at once, where the node writes its bundle in) and before
anything from the bundle is unpacked or anything secret goes in; dialling out, it is address rules allowing the node's address (or the hub's) and nothing
else, set once the sprite has fetched its bundle. A sprite whose policy reads back
otherwise, or that has a socket, is removed. Never a domain rule that allows: Fly's proxy
would end TLS for it, which the supervisor's pinned connection to the node refuses, and
would see the traffic. The gateway, the allowlist proxy and a session's egress grant reach
the sprite as tunnels over that one connection, as on Apple, so the policy needs nothing
else; either policy leaves a sprite no resolver, and dialling in its `route` is
`node-only` while the deny rule reads back as written. A session put away is suspended
(memory and disk kept), with the node opening nothing to it meanwhile, since an exec would
start it; brought back, it is resumed and the node connects in again at once (dialling
out, the supervisor redials). There are no snapshots: a repository's `prepare` runs in
each session's sprite. `tracon check-boundary` reads the API, and the bundle each sprite
is given or the way back and the release's bundle, without making a sprite; `--deep`
makes one under the node's policy, tries the way out from inside it, and removes it.
Sprites a node left behind are its own by name, and only those are listed or removed: a
sprite whose session is over goes as soon as the node sees it is, as the session ends or
as the node starts, unless the node keeps it to carry that session on after a restart;
`tracon gc` lists each of this node's sprites as a `sandbox`, keeps one an open session
runs in or, if no session explains it, one made in the last day, and with `--apply`
removes the rest (so does the `[gc]` schedule). A sprite whose session the node restarted
around is carried on, not removed: dialling in, the node connects in again and its run's
resume secret takes the sprite back.

**A node with no runtime.** A file whose `[runtime]` holds no table (an empty `[runtime]`
is how it says so) runs no sandboxes. It starts and serves everything else: its interface,
documents, plugins, the mesh and, as a home, the hub. It logs `no runtime: this node runs
no sandboxes` once as it starts, at `info`, runs no boundary checks and retries nothing,
and its row in Settings › Nodes reads `off` with that sentence. A session started on it is
refused with the same sentence; start it on a peer instead (the composer's node, `tracon
session start --node`). `tracon setup` there says there is nothing to set up.

**The move to runtime tables.** Older releases chose the runtime with `[runtime] kind`, and a
file that named none ran the host's (Apple on a Mac, Podman elsewhere). The node
rewrites such a file once, at its first start on this release, as text: comments and
everything else in it are kept, the original is kept as `node.toml.pre-drivers`, and
each change is logged. A file is in the older shape when it sets one of the keys below,
or has no `[runtime]` at all; a node with no `node.toml` reads the same way, without
writing one. The rewrite:

| Before | After |
|---|---|
| `[runtime] kind = "<name>"`, or no kind | `[runtime.<name>]` with `driver = "<name>"`, created if absent; with no kind, the runtime the node ran: `apple` on a Mac, `podman` elsewhere. Any other `[runtime.<name>]` table is commented out at the end of the file, with a line in the log |
| `[runtime] local_sessions = false` | every runtime's table commented out, and an empty `[runtime]`: a node with no runtime. `true` is dropped |
| `[placement] local_limit` | the runtime's `max_sessions`; dropped, and commented out, where that is set or there is no runtime |
| `[boundary] podman`, `[boundary] gateway_container` | `[runtime.podman] podman`, `gateway_name`; commented out on a node that does not run Podman |
| `[runtime] harness_memory`, `[runtime] approved_images` | `[sandbox] harness_memory`, `approved_images` |

A file that holds both shapes (one of those keys beside a runtime's table with `driver`)
is not rewritten, and refuses to load, naming each key and where it went, for example:
`[runtime] kind (now a runtime is declared by its own table: [runtime.<name>], with driver
= "<name>") is no longer read. The file also declares a runtime as [runtime.<name>] with
driver set, so it was not migrated: move each to where it went, or delete it`. A file the
node cannot write (a read-only mount) is read as rewritten at every start, with a warning
saying so.

`tracon setup` on a machine with no `node.toml` writes one declaring the machine's own
runtime (`[runtime.podman]` on Linux, `[runtime.apple]` on a Mac, `[runtime.kubernetes]`
in a pod) and says so; `tracon setup --no-runtime` writes one with none instead, and on a
file with no `[runtime]` at all adds an empty one, so the next start does not give it this
machine's runtime. Neither touches a file that already declares one.

For `[embed]`, a local `llama-server --embedding -m <model>.gguf` is enough; BGE-M3
and Qwen3-Embedding-0.6B (which wants `pooling = last`) are the models it was built
against. Without an endpoint, search is text-only and the Documents screen says so.
`context_tokens` caps every chunk at 7/8 of that many bytes (a tokenizer makes no
more tokens than bytes), so a paragraph too long for the cap is split at line ends,
and a line too long for it is cut, rather than refused by the server on every sweep.
Set it to what one llama-server slot holds: `--ctx-size` divided by `--parallel`,
and no more than `--ubatch-size`.

**A model per channel (in [Labs](labs.md): "Search model per channel").** With the flag
on, a channel can name its own embedding model in **Settings › Channels › Search**, or
with `tracon channel bind <channel> embed.model=<provider>/<model>`. The binding is shared
by the channel's members, and each node resolves the provider against its own
`[providers.*]`:

- unset, the channel follows `[embed]` on each node that has it on;
- `off`, it is searched by keyword only, and what was embedded of it is dropped;
- `<provider>/<model>`, that model, through the gateway on the channel's own sign-in and
  daily limit. The provider must be `openai`-shaped: a save naming another shape is
  refused. A node without the provider, or without a sign-in for the channel, searches
  that channel by keyword and Settings says why.

A change applies without a restart and embeds that channel again, and no other. A save
asks the model for one short embedding first and shows the error if it fails, but stands:
another node may be the one that reaches it. The vectors' length is read from what the
model answers. If that length changes, the channel is embedded again. `recall` and
`doc_search` add `text_only: true` to a result when the channel has a model that could not
be reached, whether its own or `[embed]`'s.

A model's `min_similarity` and `embed_context_tokens` go on its `[[providers.<name>.models]]`
entry, and mean what `min_similarity` and `context_tokens` do under `[embed]`. Setting
either says the model embeds, so it is never offered to a session. Neither are the ones a
provider's list shows to be embedding models: llama.cpp's running with `--embeddings` or
`--embedding`, and OpenAI's `text-embedding-*`.

With the "Local server" flag on too, saving a local server offers it for search: pick the
model and the channels, and the server is asked for one embedding before they are set.

`[metrics] listen` serves `GET /metrics` in the OpenMetrics text format on a
listener of its own: no credential, no input, nothing of the operator's API, and
the shipped harness NetworkPolicy does not admit its port. The families: pod
refusals and start failures by kind, sizing and reason, pod start time, runs in
flight, sessions held by state, session starts, ends, readiness and duration,
checks and preparations with their durations, repository image builds, the
gateway's model calls and tokens by provider, model and channel, and
`tracon_build_info`. Every label value comes from an enum, a configured
repository, channel or provider, or the model catalogue (any other model is
`other`); never a session id, pod name, branch, prompt, path or error text, so
every series recurs. Per-session detail is the cluster's: join its per-pod
series to `kube_pod_labels{label_tracon_dev_session=...}`. On Kubernetes,
kube-state-metrics needs
`--metric-labels-allowlist=pods=[tracon.dev/kind,tracon.dev/sizing,tracon.dev/repo,tracon.dev/channel,tracon.dev/harness,tracon.dev/phase,tracon.dev/session]`
for those labels to reach it.

The shipped node NetworkPolicy (`deploy/kubernetes/base/networkpolicy-node.yaml`)
admits ingress only from the node's own sandboxes, and only on 7426, so an
in-cluster Prometheus cannot reach 7425 until an overlay adds a rule admitting the
scraper alone, for example:

```yaml
# overlay patch to the tracon-node NetworkPolicy: append one ingress rule
- op: add
  path: /spec/ingress/-
  value:
    from:
      - namespaceSelector:
          matchLabels:
            kubernetes.io/metadata.name: monitoring
        podSelector:
          matchLabels:
            app.kubernetes.io/name: prometheus
    ports:
      - protocol: TCP
        port: 7425
```

HTML bundle previews are served from `preview_listen`, never the operator
origin, and embedded with `sandbox="allow-scripts"`. Set `preview_url` when a
reverse proxy exposes that listener; it must be an HTTP(S) origin distinct from
the operator origin. Preview capabilities expire after an hour idle and are
invalidated when their document is replaced or deleted. The preview policy
permits inline and bundle-local scripts, styles, images, and media, but denies
network connections, forms, nested frames, workers, and plugins. Fonts that
must work in the opaque-origin sandbox should be embedded as `data:` URLs.

In Documents, import an HTML file or folder, replace it, open a full-window
preview, or download the original file or ZIP bundle. Imports allow up to 256
files, 20 MiB total, and 16 MiB per file. A folder needs a root `index.html` or
one unambiguous HTML entry; browsers without folder selection can import a
single file. External fonts, CDNs, and live API connections are intentionally
blocked, not fetched automatically. HTTPS operator access needs a distinct HTTPS
preview origin configured with `preview_url`.

A document's kind is its slug's prefix, read against `[[docs.kind]]` whenever the
document is listed, searched or exported, not taken from what it was filed as when
written. So a kind added, renamed or removed applies at once to every document
already there, with no step to reclassify them: a removed kind's documents show as
`other`, and the export leaves their files alone, as it does any file without a
kind's prefix. The reverse holds too: adding a kind puts the `<prefix>-*.md` files
already in the export directory under the export's management, so a file there that
is not a document is deleted at the next export. Two kinds are the node's own and cannot be configured: `shown` (what
`show_work` wrote) and `plan`.
An entry that names one of them, `other`, or a prefix already listed, is refused.
`doc_write` and `doc_search` offer agents the list as it is, and the Documents screen
groups and filters by it (`GET /api/docs/kinds`).

CLI import and export are Markdown-only. Agents manage documents of either
format: `doc_write` takes `format` (`markdown`, the default, or `html`), and
writing the other format converts the document in place, keeping its id,
archived and pinned state. HTML from `doc_write`, `PUT /api/docs/{ch}/{slug}`
with `"format": "html"`, or `tracon doc put --format html` is one page, stored
through the same writer, path checks and limits as an import and served only
from the preview origin; replacing a multi-file bundle drops its other files,
and the approval's title says how many. Markdown over an HTML document retires
its bundle. `doc_edit` changes a Markdown document by exact-match replacements
(`edits`, 1 to 64 `{old_str, new_str}`, applied in order, all or none, each
`old_str` matching exactly once), so a one-line change does not resend the whole
body; it requires `if_hash`, refuses HTML (use `doc_write`), is approved as
`doc_write` is, and its approval shows the diff the edits make. `doc_delete` removes
a document of either format with its bundle, is always asked, and refuses shown
work. `doc_archive` (`{slug, archived, if_hash?}`) archives a document, or restores
it with `archived: false`, by the same flag-only path as `PUT /api/docs/{ch}/{slug}`
with `archived` and no body (and `tracon doc archive|unarchive <slug>`): body, hash
and bundle are unchanged. It is always asked, even for a working note, its card
names the slug, the action (archive or restore) and the document's title, and it
refuses shown work. All four take `if_hash` from `doc_read`, across a change of
format; a held call without one is pinned to the version it was asked about. A
reserved slug, an unknown format, an HTML body over the per-file limit, a
`doc_archive` without a boolean `archived`, or a `doc_edit` that does not apply is
refused before the call is held.

## Where a setting applies

Every setting has one scope, fixed by where it is kept, and the scope says which
nodes share it:

- **Node**: this node's alone, never replicated. Everything in `node.toml` is node scope,
  but for a `[[repo]]` entry its channel has recorded, and so is what Settings and the
  CLI write there.
- **Channel**: a record signed by the operator key and sent only to the nodes that hold
  the channel, in a mesh whose nodes pin that key. A node that does not hold the channel
  never receives it; each node applies the newest record it holds, by when it was signed,
  never by when it arrived. A change is made on a node that holds the key (see
  [More nodes](../guides/mesh.md)). Outside a mesh, or before the key is pinned, these
  are kept by the node like any other of its settings. Credentials are the exception:
  their records are sealed to the channel's nodes and written by the node each sign-in
  came from, so a refresh never waits on the operator key.
- **Mesh**: signed by the operator key and the same on every node.

The tables of `node.toml`, each node scope:

| table | scope | note |
|---|---|---|
| `node_name`, `[harness]`, `[harness.subagent_limits]` | node | |
| `[boundary]`, `[gateway]`, `[sandbox]`, `[upstreams]`, `[[upstreams.host]]` | node | |
| `[session]`, `[runtime]` and its `[runtime.*]` tables | node | runtimes and their limits |
| `[placement]`, `[placement.channel.*]`, `[[placement.repo]]`, `[placement.repo.require]` | node | where this node's sessions may run, which another node decides for its own |
| `[[repo]]` | node, or channel | an entry for an absolute path is always this node's. In a mesh that pins the operator key, an entry named by a forge identity becomes the channel's record (below), and the table is refused here afterwards |
| `[[service]]`, `[[mcp_server]]`, `[[provider_cli]]` | node | |
| `[plugins]`, `[[plugin]]` | node | the owners this node allows, and its settings for each plugin, `channels` (where each is offered) among them. Which release plugins run, at which version, is the mesh's (below) |
| `[providers.*]`, `[providers.*.price]`, `models` | node | an upstream may be one machine's own (`http://127.0.0.1:8080`), and the models a node discovers are its own data |
| `[publish]`, `[publish.style]`, `[github.dispatch]` | node | the programs this node runs; a channel's publish settings are its bindings |
| `[mesh]`, `[mesh.sandbox_relay]` | node | the home address, listeners and timers |
| `[memory]`, `[supervision]`, `[work]`, `[[work.priority]]`, `[review]` | node | |
| `[notify]`, `[auth]`, `[external]`, `[remote]`, `[[remote.gateway]]` | node | |
| `[docs]`, `[[docs.kind]]`, `[embed]` | node | |
| `[spend]`, `[search]`, `[gc]`, `[metrics]` | node | |

Kept elsewhere, at channel or mesh scope:

| setting | scope | where it is changed |
|---|---|---|
| a channel's shared bindings: phase models, budgets and ceilings, exhaustion policy, review triggers, publish settings, the follow-up setting, whether it is archived | channel (`bindings`) | Settings → Channels, `tracon channel bind`. `notify`, `external_stopped`, `external_paused` and `remote_stopped` stay each node's own |
| the launch manifest: each skill, instruction and agent | channel (`manifest/<kind>/<name>`) | Settings → Channels, a session's setup notes |
| authority grants and saved fetch allows for the whole channel | channel (`grant/<id>`) | Settings → Everywhere › Signed policy. A grant for one session is its node's |
| a repository's setup, named by a forge identity | channel (`repo_record`) | Settings → Channels → Repositories, `tracon repo set` |
| credentials and provider sign-ins | channel (`CredentialRecords`) | a sign-in, `tracon credential import` and `share`, Settings. Written by the node the sign-in came from, not the operator key; kept only by the nodes it lists in `nodes`, and one that lists none is its node's alone |
| which node owns a replicated plugin's data | channel (`plugin_owner/<plugin>`) | Settings → Channels → Plugins on a node that holds the operator key, named once. The data itself is the owner's; the others keep a read copy (`PluginSnapshot`) |
| policy: the signed rules | mesh | `tracon policy`, Settings → Everywhere › Signed policy |
| which plugins run from a release, and at which release | mesh (`plugin/<name>` on `@mesh`) | `tracon plugin add`, `update`, `rollback` and `rm` on a node that holds the operator key, which signs the change; every other node installs or removes it to match, with no card. A plugin from a local archive stays its node's |
| the node list | mesh | `tracon mesh invite`, `admit` and `remove`; the hub's member list |
| which [Labs](labs.md) features are on | mesh (`labs` on `@mesh`) | Settings → Everywhere › Labs, on a node that holds the operator key |

A `[[repo]]` table for a recorded repository is refused by the configuration editor
with a message naming where it is set now, Settings → Channels → Repositories or `tracon repo
set`. A node never reads a channel's settings out of `node.toml`.

## Policy

What runs unasked, what is refused with a reason, and what reaches your queue is a
signed bundle, `policy.toml`, beside the node's state. `tracon policy init` writes
the shipped one (`node/src/policy/working-agreements.toml`) and signs it, replacing
whatever was there; to keep rules of your own, edit the file and run
`tracon policy sign` instead. The node reads it at startup, so restart it
(`tracon service restart`) after either, and `tracon policy push` hands it to the
rest of the mesh: it lists each peer as queued or not, and the running node
delivers to any peer that was offline when it comes back. A peer that refused the
bundle is not sent it again; once you have fixed that peer, run `tracon policy push`
again to resend. A bundle that is missing, unsigned or malformed has no rules, and
no rules means everything is asked.

The signing key is the operator key, and any node holding it signs. `tracon operator
key share --to <node>` gives it to another member, sealed to that node, after showing
its name and fingerprint; `tracon operator key drop` removes it from a node; `tracon
operator key status` lists which nodes hold it; `tracon operator key rotate` replaces it
and moves every member's pin; `tracon operator key offer --to <node>` and, on that node,
`tracon operator key accept` pin it on a node that joined before any policy. Settings › Everywhere › Signed policy signs
and installs on a holding node from any signed-in browser in one step, with one passkey
when the browser is not on the node's own machine, and pushes the installed bundle to
every node that runs another (no passkey: each receiver verifies the signature).

A rule allows, denies, or is left to ask. Deny wins over allow whatever the order,
and anything no rule names is asked. A deny matches its patterns anywhere in the
call, arguments included, except the `title` and `body` of `submit_review` and
`submit_report`: those only reach your queue, and a write-up of a production
incident has to be able to say so. For a brokered tool an allow names the tool
exactly and can narrow it by argument, with `*` as the only wildcard:

```toml
[[rule]]
id = "unattended-notes"
verdict = "allow"
reason = "Keeping working notes current changes nothing the operator has not agreed to."
kinds = ["tool"]
matches = ["doc_write"]
args = { slug = ["note-*", "repo-*", "meeting-*", "inbox-*"] }
```

The shipped bundle's `unattended-notes` rule names no slugs. It says
`args = { slug_working_note = true }` instead, which matches a `doc_write` or `doc_edit` whose slug
is of a kind `[[docs.kind]]` marks `working_note = true`, so which documents are
working notes is said once, beside the kinds. The trade-off is deliberate: part of
what runs unattended is now decided by `node.toml`, which is not signed. An edit of
`node.toml` is already an administrative act, gated by a passkey, so this asks no
more trust of it than its other keys do. A bundle of your own that keeps slug globs
is matched exactly as before.

The shipped bundle lets the boundary do the containing. Inside a session's
container, reading, editing and running shell commands go unasked: the container
has no route out but the egress it is granted and no credentials, and nothing it
makes reaches anyone until you approve the diff. What the bundle guards is what
crosses that boundary or speaks in your name. It refuses publishing (`git push`,
`gh pr create` and the like) anywhere in a line; a session holds no forge or tracker
credential, and merging or moving a ticket is left to the brokered tools, which are
asked and need a narrow authority grant. It also refuses an edit
to the harness's settings (`.claude/settings…`), which would configure the harness of
whoever checks the branch out, and an edit tool's write into Git's internals
(`.git/`). It runs the brokered reads unattended — queries, lookups, searches,
pipeline and check status, job logs, documents, memory, the ledger —
and asks before every brokered write that others see: a comment, an edited or new
ticket, a pipeline run, a document other than working notes, a rewritten or deleted work item.
A tool whose kind the node does not know is asked. The narrative a call carries (a
review's or report's title and body, a review's forge description and comment, a ticket's summary and description, a comment,
a reply, a document's body) is text, not an action, so it is left out of deny
matching: a comment can say "production" or quote `gh pr merge`. The fields that say
where it goes are still matched.

A bundle of your own can be narrower. An allow can name commands by their leading
words (`git status`, `cat`), and then a line that chains commands with `|`, `&&`,
`||` or `;` is allowed only when every command in it would be on its own, with a
redirection, substitution or variable asked. For a file action, an allow pattern
ending in `/` covers what is under it.

Two things are allowed without a rule, which matters under a narrower bundle. One
of your required checks (a `[[repo]]` entry's `checks`), run exactly as configured, does
not ask before it runs. And a card offers **Allow … for this session** beside Allow
and Deny: the call is answered once, and later calls in the same scope run unasked
until the session ends — a command by its tool and subcommand (`cargo test …`), a
one-word command or a chain only exactly as written, a brokered tool by name. Both
are recorded in the session's log with the rule that let the call through, and
neither reaches past a signed deny.

### Fetching pages

`web_fetch` is decided URL by URL under the kind `fetch`, with deny by default: a URL
is fetched unasked only when an allow rule naming `kinds = ["fetch"]` covers it (an
allow rule that names no kind never allows a fetch), or a pattern saved to the
channel's fetch allow list does. A pattern with a scheme is a glob over the whole URL;
one without is a glob over the host, on any scheme, port and path:

```toml
[[rule]]
id = "documentation"
verdict = "allow"
reason = "Reference documentation the agents read."
kinds = ["fetch"]
matches = ["https://docs.rs/*", "*.python.org"]

[[rule]]
id = "no-paste-sites"
verdict = "deny"
reason = "Nothing is fetched from paste sites."
kinds = ["fetch"]
matches = ["*.pastebin.com"]
```

A deny matches its patterns as globs and, as every deny does, as substrings. The
channel's own list is authority grants of the action `fetch`, whose target is a
pattern: **Save to channel** on a fetch card adds one, and **Settings → Everywhere
policies** lists, adds and revokes them like any grant. A grant denying a pattern
refuses it on that channel even where the bundle allows it; a signed deny wins over
every grant, and a saved allow fetches only while the signed bundle is intact. A
pattern that names no host of its own (`*`, `https://*`, `*.com`) is refused as a
grant: opening the whole web is a signed rule. Anything else is asked.

## Granting authority

Merging, publishing, deploying, and calling a plugin tool its manifest marks
`consequential` (jira-review's `transition`) are not something a policy rule's
argument text matches unattended — they are scoped grants, made and revoked one at
a time in **Settings → Everywhere › Signed policy**, beside the signed rules they sit
under. A grant names one target (a pull request, a merge request, a deployment job,
or one plugin call, `plugin_call` on `plugin:<plugin>__<tool>:<sha256 of its
arguments>`, which the call's card names) and, for merge, publish, and deploy, the
one commit it covers; the branch moving to a later sha makes the grant no
longer apply, rather than carrying it forward. A publish grant also binds what the
forge will show: an update's target names the change (`…:change:<n>:prose:<hash>`),
and the hash covers any separate description or comment. A publish that rewrites
a branch's history, whether or not a change is open for it, is never granted
around: it always asks. A signed policy deny always wins over a local grant,
however narrow it is scoped: what it refuses stays refused until the signed
bundle itself changes, never by granting around it. Revoking a grant, or letting it expire, takes effect on the next
action the node reads it for, not one already dispatched.

## Where things live

| | macOS | Linux |
|---|---|---|
| `node.toml` | `~/Library/Application Support/tracon/` | `~/.config/tracon/` |
| database, credentials, identity, harness volume, managed repos, plugins, scratch | `~/Library/Application Support/tracon/` | `~/.local/state/tracon/` |
| harness socket | (TCP `127.0.0.1:7421`) | `$XDG_RUNTIME_DIR/tracon/harness.sock` |
| the CLI, and the binary the service runs | `~/.local/bin/tracon` | `~/.local/bin/tracon` |
| the service | `~/Library/LaunchAgents/com.tracon.node.plist`, logs in `~/Library/Logs/tracon.log` | `~/.config/systemd/user/tracon.service` |

`TRACON_STATE_DIR` overrides the state directory outright and `TRACON_CONFIG_DIR` the
directory holding `node.toml`. `TRACON_LISTEN` or `serve --listen` moves the API off
`127.0.0.1:7420`. A node beside a real one needs all three and its own runtime names
(see [A scratch node](../guides/install.md#a-scratch-node)).
