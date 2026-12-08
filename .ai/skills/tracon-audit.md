---
name: tracon-audit
description: Periodic audit of this repository's code and comment quality. Reads what changed since the last run plus one slice of the tree, and files the findings as ready-to-build GitHub issues.
---

# Auditing tracon for code and comment quality

This repository is about 500,000 lines of Rust, TypeScript and Svelte, most of it
written by agents. The audit exists to catch what review of a single pull request
cannot: duplication across modules, comments that went stale when code elsewhere
changed, and patterns that drifted apart. Each run is small. It reads what changed
since the last run and one slice of the tree, so the whole tree is read in full
about once per rotation.

The audit changes no code. Its output is GitHub issues that a later session builds,
and one summary issue per run that carries the state to the next run.

A bug found along the way is not an audit finding. Report it as a bug in the usual
way, without the `audit` label, and carry on.

## What counts as a finding

Comments, judged against the repository's rule that a comment gives the reason a
reader could not get from the code (a hidden constraint, an invariant, a workaround,
a deliberate deviation):

| Category | A finding when |
|---|---|
| `restates-code` | The comment says what the next lines already say. |
| `stale-comment` | The comment contradicts what the code does now. Check the behaviour before claiming this. |
| `history-comment` | The comment narrates how the code got here (what it used to do, which pull request changed it) and the present reason does not need that history. |
| `missing-why` | Code a careful reader would find surprising has no comment giving the reason. |

A long comment is not a finding. Many comments here run to a paragraph because the
reason is a measurement or an incident, and those are the ones worth keeping.

Code:

| Category | A finding when |
|---|---|
| `duplication` | The same logic exists in two or more places and would have to change together. |
| `dead-code` | Nothing reaches it: an unused item, a branch that cannot be taken, a flag nothing sets. |
| `wrong-layer` | Logic sits in a module that should not know about it, or an abstraction has one caller and adds nothing. |
| `oversized` | A function or file does several jobs and has a natural seam to split on. Size alone is not a finding. |
| `error-handling` | Errors are swallowed, flattened to strings where callers need to tell them apart, or handled differently for the same failure. |
| `naming` | The same thing has different names in different places, or a name says something the item no longer does. |

Not in scope: formatting, anything `cargo clippy` or `svelte-check` already reports,
generated files, test fixtures, `CHANGELOG.md`, and the prose in `docs/`. Tests are
in scope for comments and for duplicated helpers, not for size.

## Where the state lives

There is no state file. Everything is in GitHub issues on `cosmicspork/tracon`:

- **`audit`** labels a finding issue. One issue is one pull request's worth of work.
- **`audit-run`** labels a run summary. Exactly one is open at a time: the latest.

Every finding has a fingerprint, written on a line of its own in the issue body:

```
fp: <category> <crate-or-package>::<module path>::<item>
```

For example `fp: stale-comment node::review::publish::push_branch` or
`fp: duplication spa::lib/approval.ts::summarise`. Use the item's path, never a line
number, so the fingerprint survives edits around it. A finding about a whole file
ends at the module.

At the start of a run, build the set of known fingerprints:

```bash
gh issue list --label audit --state all --limit 1000 --json number,state,stateReason,body
gh issue list --label audit-run --state all --limit 1000 --json number,state,body
```

| Where the fingerprint is | What it means |
|---|---|
| An open `audit` issue | Known. Do not report it again. |
| An `audit` issue closed as not planned | Declined. Never report it again. |
| Under "Declined" in any `audit-run` issue | Declined. Never report it again. |
| An `audit` issue closed as completed | Fixed. If it is back, report it as a regression and link the old issue. |
| Under "Needs decision" or "Not yet filed" in the open `audit-run` issue | Carried forward. Handle it in this run (see below). |

## A periodic run

1. **Read the state.** Take the audited commit and the next slice from the open
   `audit-run` issue. If there is none, stop and say so: the baseline has not been
   run.
2. **Take the numbers.** Run the commands under [Trend numbers](#trend-numbers) at
   `origin/main`.
3. **Scope the read.** List the source files changed since the audited commit:

   ```bash
   git diff --name-only <audited>..origin/main -- '*.rs' '*.ts' '*.svelte'
   ```

   Read each changed file whole, not only its hunks, since a change often leaves a
   comment further down untrue. Where a public item changed, read its callers too.
   Then read the rotation slice in full. If the changed files alone exceed about
   40,000 lines, read those with the most commits in the range and name the rest in
   the run summary as not read.
4. **Verify every finding.** Before a finding counts, a second reader that is given
   only the claim and the location, not the reasoning behind it, tries to show it
   is wrong. Drop what does not survive. Expect to drop a third or more.
5. **Remove what is known**, using the fingerprint set.
6. **Group into issues.** Group findings that one pull request would fix: the same
   category in the same area, small enough to review in one sitting. Split a larger
   theme by crate. Where a check could stop the theme coming back (a clippy lint in
   `[workspace.lints]`, a script under `scripts/` that `just check` runs), make
   adding that check one of the acceptance criteria.
7. **File what is ready.** An issue is ready to build when it has acceptance
   criteria and no open design question. File at most five per run, highest value
   first, starting with anything carried forward under "Not yet filed". The rest go
   under "Not yet filed" in the run summary.
8. **Ask once about the rest.** Findings that need a decision (which of two
   patterns wins, whether an abstraction should exist) are not filed. After filing,
   ask the operator about all of them in one question, each with a recommendation.
   File what they approve, list what they turn down under "Declined", and list
   anything unanswered under "Needs decision". A run with nobody to ask puts them
   all under "Needs decision".
9. **Write the run summary** as a new `audit-run` issue, then close the previous
   one.

Issues go through the gated issue tool the harness provides (`issue_create` with
`labels`, `issue_close`), so the operator sees each one before it is posted.

## A finding issue

Title it as the pull request that would fix it, with the type that pull request
will carry: `refactor(scope): ...`, or `docs(scope): ...` when only comments change.
An audit fix does not change behaviour, so never `fix` or `feat`.

```markdown
## What

One paragraph: the problem and why it costs something.

## Instances

- `node/src/review/publish.rs` `push_branch`: what is wrong here.
  fp: stale-comment node::review::publish::push_branch
- ...

## Acceptance criteria

1. ...
2. `just check` passes with no change in behaviour.

## Out of scope

What a builder might be tempted to fix alongside and should leave.
```

Label it `audit`. Name files and items, since line numbers will have moved by the
time it is built.

## The run summary

Title: `audit run: <date> at <short sha>`. Label: `audit-run`.

```markdown
audited: <full commit sha of origin/main>
slice: <the slice read this run>
next-slice: <the one after it>

## Numbers

| | This run | Last run |
|---|---|---|

## Filed

- #123 refactor(node): ...

## Needs decision

- The question, the options, the recommendation.
  fp: ...

## Not yet filed

- One line per group, with its fingerprints.

## Declined

- fp: ...

## Not read

Changed files skipped for size, if any.
```

Copy "Needs decision" and "Not yet filed" forward from the previous summary, minus
what this run settled or filed. "Declined" lists only what this run declined: the
earlier lists stay in their own closed issues and are still read.

## Rotation

One slice per run, in this order, then back to the top. A slice that has grown past
about 40,000 lines is split, and a new top-level directory is added to the nearest
slice; say so in the run summary and propose the edit to this table.

| # | Slice |
|---|---|
| 1 | `node/src/mcp` |
| 2 | `node/src/http` |
| 3 | `node/src/store` |
| 4 | `node/src/provider`, `providers`, `providers.rs`, `oauth`, `catalogue.rs` |
| 5 | `node/src/session`, `runner`, `adapter`, `continuation.rs` |
| 6 | `node/src/review`, `forge.rs`, `follow.rs`, `authority.rs`, `outcome.rs` |
| 7 | `node/src/boundary`, `gateway`, `broker`, `policy` |
| 8 | `node/src/mesh`, `plugin`, `plugin_*.rs`, `transfers.rs` |
| 9 | `node/src/config`, `config.rs`, `config_schema.rs`, `main.rs`, `manifest` |
| 10 | Everything else in `node/src` |
| 11 | `node/tests`, first third by file name |
| 12 | `node/tests`, second third |
| 13 | `node/tests`, last third |
| 14 | `proto`, `sync`, `acp`, `attest`, `hub` |
| 15 | `agent`, `sandbox` |
| 16 | `wrapper`, `packages/ui`, `scripts` |
| 17 | `spa/src/lib` |
| 18 | `spa/src/components` |
| 19 | `spa/src/routes` and the rest of `spa/src` |

## Trend numbers

These are the same commands every run, so the direction means something. The
comment counts are candidates a pattern matched, not findings: most matches are
fine.

```bash
src=('*.rs' '*.ts' '*.svelte')
# Source lines
git ls-files -z -- "${src[@]}" | xargs -0 cat | wc -l
# Files over 1,500 lines
git ls-files -z -- "${src[@]}" | xargs -0 wc -l | awk '$2 != "total" && $1 > 1500' | wc -l
# Comments carrying a to-do marker
git grep -IE '^\s*(//|\*|<!--).*\b(TODO|FIXME|HACK|XXX)\b' -- "${src[@]}" | wc -l
# Comments that may narrate history
git grep -IiE '^\s*(//|\*|<!--).*\b(for now|used to|previously|formerly|temporarily)\b' -- "${src[@]}" | wc -l
# Lint suppressions
git grep -IE '#!?\[allow\(' -- '*.rs' | wc -l
```

Add the count of open `audit` issues.

## The baseline

The first run reads the whole tree, one reader per slice, with the same rubric and
verification. It is large and runs only when the operator asks for it. It files
nothing by itself: it puts the themes on one page for the operator to triage, one
row per theme with its instance count, two or three examples, the size of the fix,
and a choice of file, decide later or drop. After triage, file what was chosen
(the five-per-run limit does not apply), then write the first run summary with
"Declined" and "Needs decision" filled from the triage, so periodic runs have a
state to start from.
