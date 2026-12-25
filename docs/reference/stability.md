# Stability

Tracon is on major version zero, and a minor release may break something. This page
says which surfaces carry a promise, what a break to each one looks like, and how a
break is announced. It describes the releases as they are; it is not a schedule for 1.0.

## How a break is announced

A change that breaks anything in the first three tiers below is merged with `!` after
its type (`feat(mesh)!: ...`). release-please lists it under **⚠ BREAKING CHANGES** in
[the changelog](../../CHANGELOG.md) and, before 1.0, bumps the minor version. A patch
release (`0.x.y`) never carries one. The pull request's title is the changelog's only
text, so it says what stopped working, not what was tidied.

Releases before 0.71.0 did not mark every break. Their changelog is a record of what
changed, not a complete list of what broke.

## Tiers

| Tier | Surfaces | The promise |
|---|---|---|
| **Kept** | What a node has already written: its store, the [data contract](data-contract.md) export, session packages, exported documents | A newer release reads what an older one wrote. |
| **Versioned** | The [mesh wire contract](../../spec/README.md), the [plugin contract](plugins.md), `@tracon/ui`, the signed policy bundle | The shape changes only with its version number, and a reader refuses a version it does not know rather than guessing. |
| **Evolving** | [`node.toml`](configuration.md), the [`tracon` commands](cli.md), the names and arguments of the tools a session or an external harness is given | May change in any minor release. The change is marked, and the old spelling fails with a reason. |
| **Internal** | The HTTP API behind the interface, the Rust crates (including the `tracon-*` crates on crates.io), the store's schema, log text, metric names, the layout of the state directory | No promise. Changes are not marked. |

### Kept

- **The store upgrades in place.** A node started on a newer release migrates its
  database forward, from any earlier release, without a step by hand. Running an older
  release on a database a newer one has migrated is not supported: back up the state
  directory before an upgrade you might undo.
- **Exports stay readable.** A [data contract](data-contract.md) export, a session
  package and a document export are read by every later release with no node running.
  The data contract's own versioning rule decides what is additive there.
- **Nothing is dropped silently.** When a feature is removed, what it stored stays
  readable or is archived read-only (the pattern: store migration 125 archives the sessions of a removed harness),
  and the release that removes it says where it went.

### Versioned

- **Mesh wire contract** (`CONTRACT_VERSION` in `proto/`, pinned by `spec/vectors`).
  Every node of a mesh and its home run the same contract version: a frame or an
  enrollment of another version is refused. A release that moves the number is a
  breaking change, and the whole mesh is upgraded together, home first. Mixed-version
  meshes are not supported yet.
- **Plugin contract** (v1, [Building Tracon plugins](plugins.md)). The manifest, the
  signed caller context, the calls a plugin makes and receives, and the release
  archive's shape. Additions are not breaks. A plugin that worked against an earlier
  release of contract v1 keeps working; anything that would stop it is a break even
  if the number does not move.
- **`@tracon/ui`.** Renaming or removing a token, a base class or the theme message is
  a break; adding one is not.
- **Policy bundle.** A signed bundle a node already holds keeps being read. A release
  that ships a new bundle version says so, and the operator signs it; an unsigned or
  unreadable bundle is never treated as permission.

### Evolving

These are still being designed, and a break here is ordinary. What is promised is how
it happens:

- **`node.toml`.** A retired key is either ignored with a line in the log, when
  ignoring it is safe, or refused at load with the key's name and what replaced it. A
  node never starts on a setting it has quietly reinterpreted. An unknown key in a
  plugin manifest is refused.
- **Commands.** A removed or renamed command or flag is a break. Output meant for
  people is not a contract. The JSON output of these four commands is:
  - `tracon session start --json`
  - `tracon work start --json`
  - `tracon session show <package> --jsonl`
  - `tracon data show <export> --jsonl`

  A field or a record kind removed, renamed or given another type is a break; one
  added is not. `data show --jsonl` prints the export's records unchanged, so their
  shape is the [data contract's](data-contract.md). A JSON flag added to another
  command is not covered until it is added to this list. `node/tests/cli_json.rs` and
  `transfers.rs` (`the_package_jsonl_kinds_and_their_keys_are_a_contract`) hold the
  pinned shapes.
- **Tools.** Removing or renaming a tool a session or an external harness is offered,
  removing an argument, making an optional argument required, or changing what a
  result field means is a break. A new tool, a new optional argument and a new result
  field are not.

### Labs

A feature behind a flag in [Labs](labs.md) is outside these tiers until it graduates:
its tools, routes, screens and settings may change or go in any release, unmarked.
What it stored is not: the Kept tier holds for it like anything else.

### What is never a break

A new feature, key, command, tool or optional field. A change to or the removal of a feature in [Labs](labs.md). A change to the interface's
layout or wording. A fix that makes the node do what its documentation already said. A
default that changes only for new installations. Anything in the internal tier.

## Supported versions

Only the latest release is supported. A fix lands on `main` and ships in the next
release; nothing is backported.
