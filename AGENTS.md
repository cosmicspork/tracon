# Working in this repository

For agents and people. `CLAUDE.md` is a symlink to this file.

## Pull request titles

The repository is squash-only: the pull request's title becomes the commit subject, with
no body, and it is the only thing release-please reads. The `title` check enforces the
type; the rest is on you.

- `type(scope): subject`, with a type from `feat`, `fix`, `docs`, `refactor`, `test`,
  `chore`, `build`, `ci`, `perf`. `feat` bumps the minor version and `fix` the patch;
  don't put a feature under another type.
- **A breaking change takes `!`: `feat(mesh)!: ...`, `fix(config)!: ...`,
  `refactor(tools)!: ...`.** A `BREAKING CHANGE:` footer does nothing here, because the
  squash has no body.
- With `!`, the subject is the changelog's whole entry under **⚠ BREAKING CHANGES**.
  Say what stopped working: "`[plugins] ui_port_*` is refused at load", not "tidy
  plugin ports".
- Don't edit `CHANGELOG.md` by hand.

## What counts as a breaking change

[docs/reference/stability.md](docs/reference/stability.md) is the rule. Before opening
a pull request, check the diff against it. It needs `!` if it does any of these:

- removes or renames a `node.toml` key, or changes what an existing value means;
- removes or renames a `tracon` command or flag, or changes `--json`/`--jsonl` output
  incompatibly;
- removes or renames a tool offered to sessions or external harnesses, removes one of
  its arguments, makes an optional argument required, or changes what a result field
  means;
- moves `CONTRACT_VERSION` in `proto/` or otherwise changes the mesh wire format;
- changes the plugin contract (manifest, caller context, calls, archive shape) or
  renames or removes anything in `@tracon/ui` so that an existing plugin stops working;
- changes the data contract so that `contract_version` moves, or stops a newer release
  reading a session package, a document export or a signed policy bundle an older one
  wrote;
- removes a feature, harness, runtime or provider an operator could have configured.

Additions, internal refactors, the HTTP API behind the interface, the store's schema
(behind a forward migration) and interface changes are not breaks.

When a change does break something:

- A retired `node.toml` key is ignored with a line in the log, or refused at load with
  its name and replacement. It is never silently reinterpreted.
- Stored data stays readable or is archived read-only; a migration carries it forward.
- Update the reference it touches (`docs/reference/`, `spec/README.md`) in the same
  pull request.

If you are unsure whether a change is a break, treat it as one and say why in the pull
request's description.

## Checks

`just check` runs everything CI runs. The tests read `README.md`, `docs/guides/`,
`docs/reference/` and `spec/vectors/`, so a documentation change can fail them.

## Interface changes and the screen audit

`spa/scripts/ui-audit.mjs` screenshots every screen in every state from fixtures, with no
node: `spa/fixtures/api.json` answers the API, and `spa/fixtures/states/<area>.mjs` holds
the states. They only help while they match the interface, so keep them in step in the
same pull request:

- A screen that reads a new `/api` route, or a changed response, gets that route in
  `spa/fixtures/api.json`.
- A new screen, state or Settings section gets a state, and a state whose `act` clicks
  something you renamed or moved is fixed.
- Run `cd spa && bun scripts/ui-audit.mjs --state <id>` for the states you touched. The
  run should print nothing after the file name: no `missing` (a route without a fixture)
  and no `errors`.

## Page timing

`cd spa && bun scripts/page-timing.mjs` opens each screen of a running node (the loopback
interface, `http://127.0.0.1:7420` unless `--node` says otherwise) in headless Chromium
and prints when its content was there, when it went quiet, and its slowest `/api` calls.
It only reads. Run it before and after a change meant to make a screen faster, and give
both in the review's note: `--dist dist` times a local `bun run build` against the node's
data, so an interface change is measured before it ships.
