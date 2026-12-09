# Plugin contract vectors

The caller-context test vectors (contract v1, `params._meta.tracon`) of the two
plugins that implement it, copied verbatim:

- `sql-review.json`: `cosmicspork/sql-review@9ec963c5`, `tests/contract_vectors.json`
- `jira-review.json`: `cosmicspork/jira-review@e8e81356`, `tests/contract_vectors.json`

What the vectors check, and how a plugin verifies a context, is in
[docs/reference/plugins.md](../../../../docs/reference/plugins.md#the-caller-context-_metatracon).

`node/tests/plugin_contract.rs` checks that the node signs exactly what they
verify, and that the tests' model of a plugin refuses each tampered case at the
check it names. When the wire format changes, update both plugins and both
files here together, naming the new commits above.

Each file's `valid_preview_token` case is the node's own, not the plugin's:
its `valid` call approved from a card whose `tracon/preview` returned a token,
so the context carries `preview_token` (and an `approval_id`), re-signed with
the file's `seed` and nonce by `generate_preview_token_vectors` in
`plugin_contract.rs` (`--ignored`). Once a plugin's `contract_vectors.json`
carries `valid_preview_token` of its own, replace its file here verbatim and
name the new commit.

`preview_shapes.json` is the node's own: `tracon/preview` answers with and
without the optional `changes` and `table` members, and which of them the node
keeps, drops (the page then shows `body`) or refuses. The unit test
`preview_shapes_match_the_contract_fixtures` in `node/src/mcp/mod.rs` reads it.

## Released manifests

`manifests/` holds the `tracon-plugin.toml` each released plugin ships, copied
verbatim from the release's tag:

| File | Repository | Release | Commit |
|---|---|---|---|
| `sql-review.toml` | `cosmicspork/sql-review` | v0.6.0 | `b352e61d` |
| `jira-review.toml` | `cosmicspork/jira-review` | v0.5.0 | `d83a5236` |
| `hora.toml` | `cosmicspork/hora` | v0.8.0 | `71fee748` |
| `hoja.toml` | `cosmicspork/hoja` | v0.9.0 | `e583a84d` |
| `workboard.toml` | `cosmicspork/workboard` | v0.9.0 | `015c205e` |
| `share.toml` | `cosmicspork/share` | v1.3.1 | `32e9360c` |

`every_released_plugins_manifest_still_loads` in `plugin_contract.rs` parses each
with the node's own manifest loader. The files are only ever added to: when a
plugin releases a new manifest, add it beside the old one as
`<plugin>@<version>.toml` (or replace the latest and keep the old one under its
version), and add a row here. A manifest a past release accepted stays. One may
be removed or changed only with a breaking change to the plugin contract, in the
same pull request as that change, with `!` in its title.

## The node-socket methods and the calls to a plugin

These are pinned by tests, not files:

- `the_node_socket_methods_keep_their_params_results_and_error_codes`
  (`plugin_node_socket.rs`) holds the list of methods a plugin may call, sends
  each one only the params `docs/reference/plugins.md` documents as required,
  and asserts the documented result fields and their JSON types. It also asserts
  the guide's error codes (`-32001`, `-32601`, `-32602`, `-32003`, `-32000`) by
  number, one case each.
- `what_the_node_sends_a_plugin_keeps_its_shape` (`plugin_tools.rs`) reads what
  the fake plugin was sent (`requests.jsonl`) for `tools/call`,
  `tracon/preview` and `tracon/format/convert`: the method, the documented
  params, and where `_meta.tracon` sits.

An added method, optional param or result field passes both. A removed or
renamed one fails, and may change only with a breaking change to the
contract.
