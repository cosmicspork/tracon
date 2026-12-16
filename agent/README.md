# tracon-agent

The harness tracon owns, for models that are not Claude: local llama.cpp over Chat
Completions, and the Codex subscription over the Responses API. It is a separate binary
that runs inside the boundary, like `claude`. The node supervises it and does no reasoning
of its own.

Everything first planned for it has landed (#602–#624). It has two modes:

- **Protocol mode** (the default). The node drives it over stdin and stdout and answers a
  permission request for every tool call. The node's adapter is `node/src/adapter/native.rs`.
- **Standalone** (`--standalone`). It runs one task with no node and no permission gate.
  Run it only in a directory you would let any command loose in.

## Under the node: protocol mode

stdin and stdout carry newline-delimited JSON-RPC 2.0, using the vocabulary in the
`acp` crate. That crate is shared with the node, which used it to drive omp.

| Method | Direction | Meaning |
|---|---|---|
| `initialize` | node → agent | Protocol version (1), agent info, and `agentCapabilities.loadSession` when sessions are journaled. |
| `session/new` | node → agent | The session's `cwd`, and the `mcpServers` whose tools join the six built-in ones. Answers with a new session id (a UUID). |
| `session/load` | node → agent | Carries on a journaled session in this process: the same `sessionId`, `cwd` and `mcpServers`. |
| `session/prompt` | node → agent | Runs a turn. Answers with `stopReason` (`end_turn`, `max_turn_requests` or `cancelled`) and the turn's `usage`. Under the node a turn has no request cap, so `max_turn_requests` comes only from an explicit `--max-turns`: the session budget, enforced at the gateway mid-turn, cancel and the operator bound it. |
| `session/cancel` | node → agent (notification) | Ends the running turn. |
| `session/close` | node → agent | Ends the session. |
| `session/update` | agent → node (notification) | Message and thought chunks, tool calls and their updates, context usage with each request's own usage, and retry notices. Each carries a monotonic `seq`, continued across a load, and is mirrored to `--events`. |
| `session/request_permission` | agent → node | Sent before every tool call. Only `allow_once` runs it; anything else is a refusal the model is told about. |

**Usage** follows the gateway's meaning. `inputTokens` is the prompt not read from a cache,
`cachedReadTokens` is what was, and the node can reconcile the two counts per turn. Each
`usage_update` also carries `request`: that one upstream request's tokens and `requestId`
(the response's `id`), for matching against the gateway request by request.

**A turn the agent stops itself** answers with a JSON-RPC error that says why:
- the model wrote a tool's result itself (`<tool_response>` and the like in its text), so
  nothing acts on an invented result;
- the model made two malformed responses in a row. A malformed call (no tool name, an
  unknown tool, arguments that are not a JSON object, or a call cut off by the output
  limit) is never asked about: it is shown to the node as failed, and the model gets a
  result saying what was wrong. A call written into the text instead of made counts too.

**Retries.** A model request that fails with 408, 429, 500, 502, 503, 504 or 529, a lost
connection, or a stream that breaks off is made again after 1, 2, 4 and 8 seconds, or after
the upstream's `Retry-After` when that is longer (up to 60 seconds; longer, and the turn
ends). Each retry is sent as a `session/update` with `subtype: "api_retry"`. Once any
answer text has reached the node the request is never made again: the text is kept in the
conversation, so it matches what the operator read, and the turn ends with the error.

**The journal** is what makes a session outlive its process. With `--journal-dir` (by
default `sessions/` beside `--events`), each session appends `<id>.jsonl`, written before
each step takes effect: the prompt, the model's response with its tool calls before any of
them runs, each call's start once it is allowed, and its full result. `session/load`
rebuilds the conversation from it. A call the last process died around gets a result
here:
- one that never started: "not run: the harness restarted before this call ran";
- one that started and has no result: "outcome unknown", with the model told to check its
  effects before running it again.

Either is sent to the node as the call's failed update, numbered after the last `seq` the
dead process sent.

**Compaction** keeps a session inside `--context-window`. Before a request estimated to
come within 15 % (at least 16k tokens) of it, old tool outputs beyond the newest 40k
tokens are replaced by `[Output truncated - N tokens]` if that saves 20k; a read or edit
of a file that a later edit or write changed, or a read a later read of the same lines
repeated, goes whatever its age. If the
conversation still does not fit, the same model summarises everything before the last
20k tokens (never parting a call from its result), and the summary, followed by the
harness's own record of the tool calls made and how each ended, and the operator's
messages word for word, replaces it. The record and the operator's words are copied, not
summarised, so a summariser that guesses cannot change what the agent believes ran or was
asked for. For a small window those sizes scale
down. A request the upstream refuses as too long (`exceed_context_size_error`) is
compacted and made once more, with or without a declared window; a second refusal ends
the turn. Each step is journaled (`pruned`, `compacted`) and reported to the node as a
`context_compacting` update when it starts and a `context_compacted` update when it is done.
The node can also ask for a compaction between turns (`_tracon/compact { sessionId }`,
refused while a prompt runs): it summarises even a conversation pruning alone would fit,
and is answered as a prompt is, with the summary request's usage and `compacted: false`
when there was nothing to compact.

**Credentials and the model** come from the command line, never from the session. The
node passes `--providers`, a file it stages per session listing each `openai`-shaped
provider's gateway URL, key variable and declared models, with `--model provider/model`.
The file wins over `--base-url`, `--api-key-file` and their `TRACON_AGENT_*` variables, so
a repository image cannot redirect a session. Without it, `--base-url`, `--model` and
`--api-key-env` (the name of the variable holding the key) say the same directly.
`--context-window` and `--system-prompt-file` complete it.

**The system prompt**, in order:
1. the built-in orientation;
2. the node's text;
3. the repository's `AGENTS.md` and `CLAUDE.md`, recorded in the events file as read.

Nothing but the protocol is written to stdout.

## Standalone

```sh
cargo build --release -p tracon-agent
target/release/tracon-agent --standalone \
  --base-url http://127.0.0.1:8080/v1 --model qwen3-8b \
  --api-key-file ~/.config/llama-server.key \
  --cwd /path/to/scratch/repo --events run.jsonl \
  --prompt "Add a mul(a, b) function to calc.py after sub."
```

The prompt can also come from stdin. Other flags:

- `--max-turns` (default 20).
- `--temperature` and `--min-p`. llama.cpp's `min_p` default of 0.05 may need 0.01.
- `--no-think`, which sends Qwen3's `enable_thinking=false`.
- `--parallel-tools true|false` (default `true`): whether several calls may come in one
  response.
- `--reasoning-effort` (`low`, `medium`, `high`, …), on the Responses wire.

- `--wire chat|responses` (default `chat`). With `--providers` the provider's shape
  decides: `openai` is Chat Completions, `openai-codex` is Responses.

Under the node, a model's `parallel_tools` and `reasoning_effort` in `node.toml` reach
the agent through the providers file; a flag given on the command line wins.

Exit codes:

| Code | Meaning |
|---|---|
| 0 | The model answered without a tool call. |
| 1 | Error. |
| 3 | The turn limit was reached. |
| 4 | The context window was exceeded, and compacting the conversation did not bring it within. Nothing is truncated. |
| 5 | The agent stopped the turn itself (see above). |

On `chat` the endpoint must speak OpenAI Chat Completions with streamed tool calls. For
llama.cpp that means `--jinja`, with the server's built-in `--tools` left off.

On `responses` (the Codex backend) nothing is stored upstream (`store: false`), so each
request replays the conversation. The system prompt goes in `instructions`, which the
backend accepts as ours. Reasoning comes back as encrypted items, kept in the
conversation as `Opaque` blocks and sent again in place, without their ids. The session
id goes as `prompt_cache_key` and the `session_id` header, without which the backend's
prompt cache rarely hits. No `max_output_tokens` is sent; the backend refuses it. The agent's own tools are sent
`strict`, with optional fields made nullable, so the upstream holds the model to their
schemas; a node tool's schema is its server's and goes as it came.

## Events

`--events` writes one JSON object per line. Without it they go to stderr. The events are:

- `start`
- `request` and `response`. A response carries:
  - usage and `request_id`;
  - wall time, time to first token and tokens/s;
  - llama.cpp's own `timings`.
- `tool_call` and `tool_result`
- `retry`, with the attempt, the wait and the error
- `stopped`, with the reason
- `error`
- `end`, with the outcome and totals.

In protocol mode the file also records the session (`session`, with which instruction
files were read, and on a load how much was restored and which calls were left open) and
each `update` with its `session_id` and `seq`. The file is appended to, never truncated.

## Tools

The tools are `read`, `edit`, `write`, `glob`, `grep` and `shell`, plus `spawn` (see
Subagents), and nothing else.
Standalone, and under any ACP caller that does not say otherwise, every path is
resolved inside the working directory (`--cwd`, or the session's `cwd`): escapes with
`..`, absolute paths and symlinks that lead outside it are refused. The node launches the
agent inside a sandbox it manages with `--sandbox-files`; there the five file tools take
any path the sandbox process can reach, as `shell` already does, with relative paths
starting at the session's working directory. The sandbox's mounts and file permissions
decide, so a delivered handoff bundle (mounted read-only) can be read, globbed and
grepped at the absolute path its first prompt names, and not written, and the node's
permission gate still asks before every call. `--sandbox-files` is refused with
`--standalone`. `glob` and `grep` respect `.gitignore`. `shell` runs `sh -c` with piped
output, a timeout, and its process group killed on timeout. It is not a PTY (see *Not
built*). While a
command runs, the last 2 KiB of what it has printed goes to the node once a second (a
running `tool_call_update` whose `rawOutput` is the tail), so the session shows it before
the result.

### Hashlines

`read` and `grep` show each line as `LINE:HASH|text`, for example `12:a3f9|def main():`.
`HASH` is the first four hex characters of the SHA-256 of the line. `edit` names lines by
these anchors:

```json
{"path": "calc.py", "edits": [
  {"op": "replace", "start": "5:05a6", "end": "6:dd3b", "text": "def sub(a, b):\n    return b - a"},
  {"op": "insert_after", "start": "10:e27d", "text": "print(mul(2, 3))"}
]}
```

The ops are `replace`, `delete`, `insert_after` and `insert_before`.

Every anchor is checked against the file before anything is written, and one mismatch
refuses the whole call. The refusal shows what the line is now. When a model paired one
line's number with another line's hash, it shows both lines rather than guessing between
them. A successful edit returns fresh anchors around the change.

## Subagents

`spawn` hands a task to a subagent: a child conversation in the same process, with the
same tools, its own orientation, and the task as its first
message. It ends by calling `finish`, a tool whose parameters are the `result_schema`
the parent gave (default `{summary: string}`); a result that does not fit the schema is
refused and asked for again, and that object, as JSON, is the spawn call's result. A
child that answers in prose instead is reminded once, then stopped.

- **Parallel.** The spawn calls in one response are asked about in turn, then those
  allowed run at once, four at most, and their results come back in the order they were
  made. Any other call still runs one at a time. A model can only put several calls in
  one response when its `parallel_tools` is on, as it is unless turned off
  (`--parallel-tools false`, or `parallel_tools = false` on the model in `node.toml`);
  off, each spawn comes in a response of its own and the children run one after another.
- **Model.** `model` may name any model the node declares under the session's provider;
  by default a child uses the parent's. Nothing outside that provider can be named.
- **Asked like the parent.** Each of a child's calls goes to the node, which shows it
  under the spawn call (`parentToolCallId`), with an id of its own (`<spawn id>/<id>`)
  and a title that starts with the child's task. Spawning itself is kind `think`, which
  the shipped policy allows.
- **Paid by the parent.** Children use the session's gateway key, so the session's
  budget covers them; each of their requests is reported by id like the parent's, and
  their usage is part of the turn's.
- **Budget.** A run is told to wrap up once it has made its request budget
  (`--subagent-requests`, 200), and stopped at half as many again, with what it last said
  passed on as its result.

### Batches: sub-agents that stay

Under the node, `spawn` also takes a batch: a shared `context` and a list of `tasks`,
each with a `name`, an `agent_type`, its `task`, and optionally a `model`,
`result_schema` and `blocking`. Each task becomes a named sub-agent (`crew.rs`):

- **In the background.** The call returns the names at once; each result reaches the
  parent as a message (`[result from `name`] …`) before its next request. `wait` blocks
  until named sub-agents, or any of them, are done and returns their results. A task
  marked `blocking` is waited for in the spawn call itself. A session's turn does not
  end while its sub-agents work: it waits for their results.
- **They stay.** One that returns is kept idle with its conversation, and parked after
  `--subagent-park-secs` (420). `message` sends text to a sub-agent by name, to the
  agent that started the caller (`parent`), or to a sibling: one at work reads it with
  its next tool result, an idle, parked or stopped one starts again on it and answers
  with `finish`. The operator can do the same from the session page
  (`_tracon/subagent_message`), and stop one alone (`_tracon/subagent_stop`).
- **Limits.** `--subagent-parallel` (4) work at once, the rest wait for a place;
  `--subagent-depth` (1) is how deep they nest. The node passes these from
  `[harness.subagent_limits]`.
- **Reported.** Each change of standing is a `subagent` update, and each message a
  `subagent_message`; a sub-agent's calls carry `<spawn id>/<name>` as their parent.
- **Journaled when idle.** A sub-agent is written to the journal as it goes idle, so a
  reloaded session has it back, parked. One cut off mid-run is not: its spawn comes back
  as any call the process died in.
- **Asked like the parent.** Nothing is allowed because the caller is a child, and
  there is no mode that approves a child's calls on its own.

## Using it on a node

Every node runs it: `tracon setup` builds its image beside Claude Code's, and a model on
any provider that is not Anthropic's runs on it.

1. Give an `openai`-shaped provider some declared models (an `openai-codex` sign-in has
   its own by default). For the llama.cpp server on this
   machine, for example:

   ```toml
   [providers.local]
   credential = "local"                # an api_key credential holding the server's key
   upstream = "http://127.0.0.1:8080"  # the node dials it, so host loopback works
   shape = "openai"
   models = [{ id = "qwen3-8b", context = 32768 }]
   ```

   Also add the upstream host to `[gateway] allow_hosts`.
2. Run `tracon setup`. It fetches this version's harness bundle, which carries
   `tracon-agent`. For a version with no release yet, build a binary with
   `just native-agent`, assemble a bundle with `just bundle <arch> --agent <path>`, and
   point `[sandbox] bundle` at it.

Models on that provider then start on `native` directly.

## Decisions

- **Translation lives in the harness, not the gateway.** The gateway stays a
  credential-injecting, usage-counting proxy that forwards either wire's body untouched;
  the Responses API's round-tripped items make the wire a property of the conversation.
- **The command line is the only input.** No credential, catalogue, settings store or
  project discovery: the node's `--providers` file and system prompt say everything, so
  there is nowhere for an "always allow" to persist. The node checks the protocol version
  at `initialize`; there is no separate manifest digest for the agent to verify.
- **No per-family tool dialect** (a Qwen-specific in-band call format, say) unless
  llama.cpp's template parser fails on a target model. The fabricated-result guard stays
  regardless.
- **The journal decides an interrupted call's outcome**, not a node query, and after a
  restore the node carries the work on once, unattended.
- **A compaction summary is never the only record.** A weak local summariser was seen
  writing an unread part of a file, and once half the task, as done; what ran and what the
  operator asked are copied into the summary, not summarised.
- **Subagents run in the agent's process**, nested in the parent's log, with the parent's
  tools and provider, one level deep.
- **Not borrowed from oh-my-pi**, on principle: project-input auto-loading, persisted
  approval grants, provider fallback chains, and its scope features (URL schemes, eval
  kernels, LSP/DAP, an advisor model, TTSR). Its compaction, retry and restore rules are
  where the ones above came from.
- **Phase 3, the OpenAI API with an API key, was dropped**: llama.cpp already exercises the
  Chat Completions encoder, and the Codex subscription is reached only over Responses.

## Not built

None of these was missed on a real task; each waits until one is.

- **`shell` as a PTY.** It runs `sh -c` with pipes, its output streamed to the node as it
  comes; nothing interactive has needed a terminal yet.
- **Elision by a tool's `useless` flag.** Superseded reads and edits are elided instead.
- **A short orientation for small context windows.** Only compaction's sizes scale down.
- **A declared `cache` capability per model** (`explicit`, `prefix`, `none`). The prompt is
  assembled stable-prefix first for every model, which is what each cache rewards.
- **Wall-clock time in the budget.** Local generation runs at about 15 tokens/s, so a
  session's tokens can be cheap while its hours are not.
- **A record of the Codex request shape on each session.** The Codex backend accepts what
  Codex CLI sends, so a header or item type it stops accepting breaks the encoder with
  nothing in the session to compare against. The encoder pins what it sends
  (`wire/openai_responses.rs`); recording it per session would make drift visible.
