# Agents off this host, through agentgateway

An [external harness](external-harness.md) runs on the node's own machine, as
you. A **remote agent** runs anywhere else (a hosted assistant, a teammate's
laptop, an agent in another cluster) and reaches a channel's tools through
[agentgateway](https://github.com/agentgateway/agentgateway). The gateway signs
in the agent its own way; the node believes only the gateway's signature.

| | **External agent** | **Remote agent** |
|---|---|---|
| Runs | on the node's own host, as you | anywhere; reaches the node through agentgateway |
| Door | `/mcp/external/{channel}` on the operator listener | `/mcp/remote/{channel}` on `[remote] listen` |
| Authenticated by | loopback is you, else the operator token | the gateway's signed token; loopback means nothing |
| Identity | none; `x-tracon-agent` is a display label | `gateway` and `sub` (and `client`) from the verified token |
| Lane | whatever the harness sends | `remote:<gateway>/<sub>`, derived, so things can be its own |
| Config | `[external]` | `[remote]`, `[[remote.gateway]]` |

Pointing a gateway at `/mcp/external/{channel}` instead makes every agent behind
it you: the gateway proxies from loopback, and loopback is the operator there.
Use `[remote]`.

## What a remote agent may do

It works with the channel's content, decided by the same signed policy and
grants as every other call:

- the forge's issues: `issue_read`, `issue_list`, `issue_create`, `issue_edit`,
  `issue_close`, `issue_reopen`, `issue_comment`;
- documents: `doc_read`, `doc_search`, `doc_write`, `doc_edit` (deleting and
  archiving are yours);
- memories: `recall`, `retain`, `memory_amend`. With no project of its own, what
  it keeps is the whole channel's (scope `global`). The MCP `instructions` it is
  given on connecting index the channel's memories and ask it to retain what it
  learns;
- work items: `work_list`, `work_show`, `work_ready`, `work_discover`,
  `work_update`. What it files is marked with its lane and belongs to the whole
  channel; it never closes or deletes an item;
- every tool of the channel's plugins, each as its plugin's entry and the
  policy decide (a plugin sees an `agent` caller whose harness is
  `remote:<gateway>`);
- every tool of an `[[mcp_server]]` whose entry says `remote = true`, on the
  channels the entry lists, each call decided as for a harness you run: a signed
  denial, then the entry's `deny`, `ask` and `allow`, and a tool nobody names is
  asked;
- `approval_status`, for a call the policy asked you about.

Nothing that manages the node or runs work on it is offered, and a call to one
is refused by name: no sessions, reviews or verdicts, checks (`check_run`, the
forge's CI and pipelines), repository setup, a provider's CLI, the stash, egress
or `web_fetch`, and no tools of an `[[mcp_server]]` without `remote = true`.

What a remote agent asks for is its own. Its cards are keyed by its lane, so the
same call from another agent is another card; `approval_status` finds only its
own approvals, and no external harness or other agent reads them.

## Setting it up

Make a P-256 key pair once per gateway. The private key stays with agentgateway;
the public key goes in the node's secrets directory, because whoever can replace
it can mint agents. Write the private key as PKCS#8 (`BEGIN PRIVATE KEY`), as
`openssl genpkey` does: agentgateway v1.8.1 refuses the SEC1 form (`BEGIN EC
PRIVATE KEY`) that `openssl ecparam -genkey` writes, and stops at startup with
`failed to load EC signing key`.

```sh
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out tracon-homelab.key.pem
openssl pkey -in tracon-homelab.key.pem -pubout -out ~/.config/tracon/secrets/remote/homelab.pem
```

```toml
[remote]
enabled = true
listen = "127.0.0.1:7427"           # its own listener: /mcp/remote/{channel} and /health only

[[remote.gateway]]
name = "homelab"                    # [a-z0-9-]; the lane's first part
issuer = "agentgateway-homelab"     # the iss the gateway signs
audience = "tracon-remote"          # the aud the gateway signs
public_key = "~/.config/tracon/secrets/remote/homelab.pem"
channels = ["personal"]             # required; no wildcard
subjects = []                       # empty: any sub the gateway signs; else only these
max_ttl_secs = 300                  # exp - iat may not be more (at most 3600)
```

Restart the node, then `tracon remote show` prints the key commands and, for
each gateway and channel, an agentgateway route to paste. The route it prints
works on agentgateway v1.8.1, whose `backendAuth.jwtSign` signs static claims
only: one fixed `sub` per route, which is enough when the gateway's agents are
all yours. Giving each caller its own subject (`claimExpressions: { sub:
"jwt.sub" }` with `requiredClaims: [sub]`) needs a release after v1.8.1; the
printed route carries that variant commented out.

The route's `ttl` is a minute under the gateway's `max_ttl_secs` (240 seconds
for the default 300), never under 30 seconds and always at least 10 under the
limit. agentgateway signs `exp - iat` as the ttl plus 10 seconds, so a route
whose ttl equals `max_ttl_secs` gets every call refused with `the token lives
longer than this gateway's max_ttl_secs`. If you write the route by hand, keep
its ttl at least 10 seconds under `max_ttl_secs`.

How the agent signs in to the gateway is the gateway's to choose and is left as
you have it: `mcpAuthentication`, or `jwtAuth` behind an edge such as Cloudflare
Access that runs the OAuth exchange and hands the gateway its own token. Either
way the token claims (`jwt.sub`, `jwt.email`) are there for `claimExpressions`
once the gateway has them.

### Where the listener goes

On a host where the gateway runs too, leave `listen` on loopback. Where the
gateway runs in the same cluster as a node pod, put `listen` on the pod network
(`0.0.0.0:7427`) and admit only the gateway's namespace to that port with a
NetworkPolicy. The port must not be `[runtime.kubernetes] sandbox_port` (7426 by
default), where the node pod's sandboxes dial it; a node that would share it
refuses its config. Loopback grants nothing on this door either way: every request
needs a signed token, and one with an `Origin` or a `Cookie` is refused, so no
browser reaches it.

### What the node checks

Each request carries `Authorization: Bearer <token>`, a compact JWS whose header
`alg` is exactly `ES256` (anything else, `none` included, is refused before a
key is read). The node finds the gateway whose `issuer` is the token's `iss`,
verifies the signature with its key, and checks `aud`, that `exp` is in the
future, that `iat` is at most 30 seconds ahead, that `exp - iat` is within
`max_ttl_secs`, and that `sub` is there. A channel the gateway does not list,
or a `sub` outside a non-empty `subjects`, is `403`. Nothing else on the
request is believed: `x-tracon-agent` and its pid header are ignored here.

Both MCP eras are answered, as on the external door: a client that opens with
`server/discover` and lists tools with no `initialize` works.

## Watching and stopping

The home's **Remote agents** lists each agent by gateway, with the subject its
token named, its last call, how many there were and what waits on you, apart
from **Your own agents**. Each row expands into its recent calls; the channel's
log (`/api/external/{channel}/events`) carries every call with `caller:
"remote"`.

**Stop remote agents** on a channel (`tracon remote stop <channel>`) refuses
every remote agent there until `tracon remote start <channel>`; external
harnesses are left as they are, and `tracon external stop` leaves remote agents
alone. Taking a gateway out of `[remote]`, or a channel out of its `channels`,
refuses its next call and the run of any card it was waiting on.
