# Labs

Labs is where a new feature can ship turned off, behind a flag, so it can be tried before
it is promised. Each flag is a toggle in **Settings › Everywhere › Labs**, with its title,
what turning it on does, and the release that added it. Nothing in Labs is on until you
turn it on.

## Where a flag applies

Which flags are on is a mesh setting: the record `labs` on `@mesh`, signed by the
operator key and the same on every node, so a feature that changes what a node does
(a tool, a route, a background job) is on or off everywhere at once. Turning a flag on
or off is an admin action, confirmed with a passkey off the node's machine, on a node
that holds the operator key; on any other node of the mesh the toggles are read-only
and say so. Outside a mesh, or before the key is pinned, the node keeps the choice
itself, and a node that holds the key starts the mesh's first record from it.

A node keeps a flag it does not know, so a node on an older release passes along one
only a newer release lists, and ignores it otherwise. A flag left on after its feature
graduated or was removed does nothing.

## Stability

A feature in Labs carries no promise from [Stability](stability.md): while it is
behind its flag, its tools, routes, screens and settings may change or go in any
release, unmarked. What it stored is the exception: the store's promise holds for it
like anything else, so a feature removed from Labs leaves its data readable or archived,
and its migrations stay.

## A feature's life in Labs

For contributors. Each step is one pull request.

1. **Add.** List the flag in `FLAGS` in `node/src/labs.rs`: an `id` (lowercase words
   joined by `-`), a `title`, a one- or two-sentence `description` of what turning it
   on does, and `added_in`, the release it will ship in. Gate the feature on it: the
   node asks `labs::on(store, "id")`, the interface asks `labs.on('id')` from
   `spa/src/lib/labs.svelte.ts`, which is false until the node answers. A tool behind
   a flag is not offered while it is off. The pull request is a `feat(...)` like any
   other, and says the feature is in Labs.
2. **Graduate.** Delete the flag's entry and every check of it, so the feature is
   always on. From this release it carries the promise of its tier in
   [Stability](stability.md). Title it `feat(...)`, naming the feature as now on for
   everyone.
3. **Or remove.** Delete the entry and the feature's code. No `!` is needed, since a
   feature in Labs promised nothing, but what it stored stays readable or is archived
   read-only, as for any other removal.

A test build panics when code asks for a flag `FLAGS` does not list, so a check left
behind after a flag is deleted fails the tests rather than turning the feature off.
A flag that has sat in Labs for many releases should be graduated or removed.
