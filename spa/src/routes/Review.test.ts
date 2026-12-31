import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'

// The review page's markup, read as source: where a section sits is the
// order its tags appear in.
const review = readFileSync(new URL('./Review.svelte', import.meta.url), 'utf8')
const markup = review.slice(review.indexOf('</script>'))

test('shown work comes before the files, and the evidence grid and provenance are gone', () => {
  const shown = markup.indexOf('<ShownWork ')
  expect(shown).toBeGreaterThan(-1)
  expect(markup.indexOf('<ShownWork ', shown + 1)).toBe(-1)
  const files = markup.indexOf('<ReviewDiff')
  expect(files).toBeGreaterThan(-1)
  expect(shown).toBeLessThan(files)
  // The status line says what they said, in one line under the title.
  expect(markup).not.toContain('<section class="evidence">')
  expect(markup).not.toContain('Candidate evidence')
  expect(markup).not.toContain('<dl class="prov">')
  expect(markup).not.toContain('<div class="recover">\n      {#if control')
  // A review from before capture still says so, as a banner.
  expect(markup).toContain('verification evidence missing')
})

test('the diff is the only file list, folded from the start on every screen, with the stale files marked', () => {
  expect(markup).not.toContain('Files <b>')
  expect(review).not.toContain('function showFile(')
  const diffs = markup.split('<ReviewDiff').slice(1).map((d) => d.slice(0, d.indexOf('/>')))
  expect(diffs.length).toBe(2)
  for (const d of diffs) {
    expect(d).toMatch(/\n\s+collapsed\n/)
    expect(d).toContain('{stale}')
  }
})

test('Edit the diff lists its files in the same frame as the diff, edited ones open', () => {
  const edit = markup.slice(markup.indexOf('{#if editing}\n    {#if loadingFiles}'), markup.indexOf("{#if sinceReviewed?.diff}"))
  expect(edit).toContain('<DiffFiles items={editItems}')
  expect(edit).toContain('<span class="chip warn">edited</span>')
  expect(edit).toContain('<DiffEditor ')
  expect(edit).toContain('<Diff diff=')
  expect(edit).not.toContain('filehead')
})

test('the header names the review with its id chip, and drops the claimed jargon', () => {
  const head = markup.slice(markup.indexOf('<div\n    class="head"'), markup.indexOf('<div class="status"'))
  expect(head).toContain("<ReviewId kind={review.kind === 'report' ? 'report' : 'review'} id={review.id} />")
  expect(head).not.toContain('claimed')
})

test('one status line sits under the title, before the publish line and the verdict card', () => {
  const head = markup.indexOf('class="head"')
  const status = markup.indexOf('<div class="status"')
  const verdict = markup.indexOf('<div class="verdict"')
  const shown = markup.indexOf('<ShownWork ')
  expect(status).toBeGreaterThan(head)
  expect(status).toBeLessThan(markup.indexOf('<dl class="facts">'))
  expect(markup.indexOf('<dl class="facts">')).toBeLessThan(verdict)
  expect(verdict).toBeLessThan(shown)
  const line = markup.slice(status, markup.indexOf('</div>', markup.indexOf('{/if}\n  </div>', status)))
  // Checks, reviewer, requirements, docs, model and who submitted it, each on the line.
  for (const item of ['checkStatus.label', 'reviewerItem.kind', '{#if requirements}', 'docs {evidence.demonstrations.length}', '{session.model} · {session.phase}', 'submitted by', 'kind="session"']) {
    expect(line).toContain(item)
  }
  // The Publishes line no longer repeats the session.
  const kv = markup.slice(markup.indexOf('<dl class="facts">'), markup.indexOf('</dl>'))
  expect(kv).not.toContain('Submitted by')
})

test("the reviewer item offers each control the old row did, and the owner's refusal beside them", () => {
  const status = markup.slice(markup.indexOf('<div class="status"'))
  const line = status.slice(0, status.indexOf('{#if expanded ==='))
  for (const label of ['Start reviewer', 'Retry reviewer', 'Review this revision', 'Review again…', 'Settings → Channels', 'reviewing…']) {
    expect(line).toContain(label)
  }
  expect(line).toContain('{#if reviewerRefusal}')
  expect(review).toContain('away: reviewerAway')
  expect(review).toContain("ownerDetail?.state !== 'fetched' && review.review_session_id !== null")
})

test('each status item expands to the detail it replaced', () => {
  const at = markup.indexOf("{#if expanded === 'checks'}")
  expect(at).toBeGreaterThan(markup.indexOf('<div class="status"'))
  const detail = markup.slice(at, markup.indexOf('{/if}\n\n', at))
  expect(detail).toContain('{#each authoritativeChecks as run (run.id)}')
  expect(detail).toContain('onclick={() => (openRun = run)}')
  expect(detail).toContain('onclick={() => fold(run.id)}')
  expect(detail).toContain("{:else if expanded === 'requirements' && requirements}")
  expect(detail).toContain('renderMessage(requirements.body)')
  expect(detail).toContain("{:else if expanded === 'docs'")
  expect(detail).toContain('{#each evidence.demonstrations as demo (demo.id)}')
  expect(detail).toContain('{#each checks as c, index (index)}')
})

test('under generated details the opener sits above the agent text, which is collapsed and still editable', () => {
  const at = markup.indexOf('{#snippet generated(')
  expect(at).toBeGreaterThan(-1)
  const snippet = markup.slice(at, markup.indexOf('{/snippet}', at))
  const opener = snippet.indexOf('bind:value={opener}')
  const details = snippet.indexOf('<details class="generated">')
  expect(opener).toBeGreaterThan(-1)
  expect(snippet).toContain('placeholder="What this is and why it matters"')
  // Collapsed by default: no `open` on it.
  expect(details).toBeGreaterThan(opener)
  expect(snippet).not.toContain('<details class="generated" open')
  expect(snippet.slice(details)).toContain('{GENERATED_DETAILS}')
  expect(snippet.slice(details)).toContain('bind:value={body}')
  expect(snippet.slice(details)).toContain('bind:value={descBody}')
  // What the forge gets is previewed once, for every outgoing text, below.
  expect(snippet).not.toContain('<OutgoingPreview')
})

test('the forge text is edited in one place: the Source tab of On the forge, beside what it composes', () => {
  const at = markup.indexOf('<OutgoingPreview')
  expect(at).toBeGreaterThan(-1)
  expect(markup.indexOf('<OutgoingPreview', at + 1)).toBe(-1)
  const end = markup.indexOf('</OutgoingPreview>', at)
  const inside = markup.slice(at, end)
  // The Title and body section is gone; its editors are the Source tab's.
  expect(markup).not.toContain('Title and body')
  const editor = inside.slice(inside.indexOf('{#snippet editor()}'), inside.indexOf('{/snippet}', inside.indexOf('{#snippet editor()}')))
  expect(editor).toContain('bind:value={title}')
  expect(editor).toContain('bind:value={body}')
  expect(editor).toContain('bind:value={descTitle}')
  expect(editor).toContain('bind:value={descBody}')
  expect(markup.split('bind:value={title}').length - 1).toBe(1)
  expect(markup.split('bind:value={descTitle}').length - 1).toBe(1)
  // Read-only on a phone and for a review another node holds.
  expect(editor).toContain('{@const locked = busy || publishing || surface.phone || remoteOwner !== null}')
  // The comment stays under its checkbox, before the tabs.
  expect(markup.indexOf('bind:value={comment}')).toBeLessThan(at)
  expect(markup.indexOf('bind:value={comment}')).toBeGreaterThan(markup.indexOf('bind:checked={commenting}'))
  // The tab follows the page, so the banner's Show changes can open Changes.
  expect(inside.slice(0, inside.indexOf('>\n'))).toContain('bind:view={forgeView}')
  // The node is asked with what approve would send it.
  expect(inside).toContain('outputs: remoteOwner ? undefined : outputs')
  expect(inside).toContain('opener: opening ? opener : undefined')
  expect(inside).toContain('revision_id: revision?.id')
  const decide = review.slice(review.indexOf('async function decide('))
  const call = decide.slice(0, decide.indexOf('})\n'))
  expect(call).toContain("outputs: verdict === 'approve' && !remoteOwner ? outputs : undefined")
  expect(call).toContain("opener: verdict === 'approve' && opening ? opener : undefined")
})

test('no section shows the body twice: title and body only under On the forge, the summary one row after it', () => {
  // The standalone Summary block of title and body is gone.
  expect(markup).not.toContain('{#if summaryOnly}')
  expect(markup).not.toContain('renderMessage(review.body)')
  // The submitter's note is one row after the forge text and before the commits.
  const row = markup.indexOf('<ReviewSummaryRow ')
  expect(row).toBeGreaterThan(markup.indexOf('</OutgoingPreview>'))
  expect(row).toBeLessThan(markup.indexOf('<b>Commits</b>'))
  expect(markup.split('<ReviewSummaryRow ').length - 1).toBe(1)
  // Decided, the title and body show once, as they went, and only when they were the forge text.
  expect(markup).toContain('{:else if !summaryOnly}\n    <!-- Decided: the title and body as they went. -->')
})

test('an edited chip and Clear edits sit beside the tabs; Changes diffs each edited field by word', () => {
  const at = markup.indexOf('<OutgoingPreview')
  const inside = markup.slice(at, markup.indexOf('</OutgoingPreview>', at))
  const actions = inside.slice(inside.indexOf('{#snippet actions()}'), inside.indexOf('{/snippet}', inside.indexOf('{#snippet actions()}')))
  expect(actions).toContain('{#if anyEdited}')
  expect(actions).toContain('>edited</span>')
  expect(actions).toContain('onclick={clearEdits}>Clear edits</button>')
  const changes = inside.slice(inside.indexOf('{#snippet changes()}'))
  expect(changes).toContain('{#if !anyEdited}\n          <div class="note dim">No edits</div>')
  expect(changes).toContain('<WordDiff before={e.before} after={e.after} />')
  // The old note is replaced by the chip.
  expect(markup).not.toContain('Edited · approving publishes this version')
})

test('Clear edits restores every forge field and toggle, and the commit messages and branch with them', () => {
  const clear = review.slice(review.indexOf('function clearEdits()'))
  const fn = clear.slice(0, clear.indexOf('\n  }\n'))
  for (const f of ['title', 'body', 'describe', 'descTitle', 'descBody', 'commenting', 'comment']) {
    expect(fn).toContain(`${f} = agentText.${f}`)
  }
  // Commit messages and the branch count toward edited, so they clear too (#1194).
  expect(fn).toContain('commitMessages = {}')
  expect(fn).toContain('message = proposedMessage')
  expect(fn).toContain("branchName = target?.branch ?? ''")
  // The draft sync saves it like any edit, so it reaches other devices.
  expect(review).toContain('if (loaded) draftSync?.edit(fields)')
})

test('edited commit messages and a changed branch show the edited chip and list under Changes', () => {
  const changed = review.slice(review.indexOf('const commitChanged = $derived.by('))
  const fn = changed.slice(0, changed.indexOf('\n  })\n'))
  expect(fn).toContain('reworded[c.sha]')
  expect(fn).toContain("field: 'commit message'")
  expect(fn).toContain("field: 'branch'")
  expect(review).toContain('const anyEdited = $derived(forgeChanged.length > 0 || commitChanged.length > 0)')
  const at = markup.indexOf('<OutgoingPreview')
  const inside = markup.slice(at, markup.indexOf('</OutgoingPreview>', at))
  expect(inside).toContain('{#if anyEdited}\n          <span class="chip warn"')
  expect(inside).toContain('{#each commitChanged as e (e.field)}')
  // Each commit keeps its own Undo as well.
  expect(markup).toContain("{reworded[c.sha] !== undefined ? 'Undo' : 'Close'}")
})

test('the branch and commits sit inside On the forge, after the text it sends and before the files, with one plain ship line', () => {
  const forge = markup.indexOf('    on the forge\n')
  const preview = markup.indexOf('</OutgoingPreview>')
  const block = markup.indexOf('<div class="card on-s1 forge-commits">')
  const branch = markup.indexOf('<label class="field branch">')
  const commits = markup.indexOf('<ul class="commits">')
  const files = markup.indexOf('<ReviewDiff')
  expect(forge).toBeGreaterThan(-1)
  expect(block).toBeGreaterThan(preview)
  // No heading of its own between On the forge and the commits.
  expect(markup.slice(forge + 1, commits)).not.toContain('<div class="h4">')
  expect(markup.slice(forge + 1, commits)).not.toContain('<SectionHeader')
  // Branch first, then the commit list, then the files.
  expect(branch).toBeGreaterThan(block)
  expect(commits).toBeGreaterThan(branch)
  expect(files).toBeGreaterThan(commits)
  expect(markup).toContain('{shipLine(intent, ships, reworded)}')
  // The note that named only the head is gone.
  expect(markup).not.toContain("Ships the agent's own commit")
  expect(markup).not.toContain('Ships a new commit replacing')
  // Phone and a remote owner stay read-only.
  expect(markup).toContain('{#if change === null && !initial && !direct && !remoteOwner}\n        <label class="field branch">')
  expect(review).toContain('const rewordable = $derived(!squashing && !remoteOwner && !closed && !surface.phone)')
})

test('a draft from an earlier revision says what it overrides, with Show changes and Clear edits', () => {
  const at = markup.indexOf('{#if !closed && draftFromEarlier && forgeChanged.length}')
  expect(at).toBeGreaterThan(-1)
  const banner = markup.slice(at, markup.indexOf('{/if}\n  {#if !closed}', at))
  expect(banner).toContain('your edits are from {draftRevisionLabel} <b>· the agent changed {fieldList(forgeChanged)} since</b>')
  expect(banner).toContain("onclick={() => (forgeView = 'changes')}>Show changes</button>")
  expect(banner).toContain('onclick={clearEdits}>Clear edits</button>')
  // Inside On the forge, before the tabs.
  expect(at).toBeGreaterThan(markup.indexOf('<div class="h4">\n    On the forge'))
  expect(at).toBeLessThan(markup.indexOf('<OutgoingPreview'))
  // The footer keeps only saving, saved and the conflict.
  expect(review).not.toContain("' · written against an earlier revision'")
})

test('the opener shows only where approval sends a description, and only with the setting on', () => {
  expect(review).toContain('openerFor(generatedDetails && !closed, { change: change !== null, initial, describe })')
  // A new change's body, or the description replacing a change's; otherwise the plain editor.
  expect(markup).toContain("{#if opening === 'body'}\n            {@render generated('body')}\n          {:else}")
  expect(markup).toContain("{#if opening === 'description'}\n            {@render generated('description')}\n          {:else}")
  // Nothing else renders it: "Comment on the …" never gets one.
  expect(markup.split("{@render generated(").length - 1).toBe(2)
})

test('approval is gated on the opener and carries it to the node, which composes the body', () => {
  const conditions = review.slice(review.indexOf('const conditions = $derived('))
  expect(conditions.slice(0, conditions.indexOf('})\n'))).toContain('opener: opening')
  // A peer's review is no exception: the opener written here goes with the verdict.
  expect(review).toContain("where: surface.phone ? 'the desktop' : null")
  expect(review).toContain('{@const locked = busy || publishing || surface.phone}\n    <label class="opener">')
  const decide = review.slice(review.indexOf('async function decide('))
  const call = decide.slice(0, decide.indexOf('})\n'))
  expect(call).toContain("opener: verdict === 'approve' && opening ? opener : undefined")
  // The body and description go as written; the wrapping is the node's.
  expect(call).toContain("body: verdict === 'approve' ? body : undefined")
  expect(call).not.toContain('composed')
})

test('the opener is part of the review draft', () => {
  const fields = review.slice(review.indexOf('function draftFields()'))
  expect(fields.slice(0, fields.indexOf('\n  }\n'))).toContain('opener: opener || undefined')
  const apply = review.slice(review.indexOf('function applyDraft('))
  expect(apply.slice(0, apply.indexOf('\n  }\n'))).toContain('if (d.opener !== undefined) opener = d.opener')
})

test('review threads sit after the diff and before the verdict bar, and start from a line picked in the full diff only', () => {
  const diff = markup.indexOf('<ReviewDiff\n        diff={review.diff}')
  const threads = markup.indexOf('<ReviewThreads')
  const bar = markup.indexOf('<div class="decide"')
  expect(diff).toBeGreaterThan(-1)
  expect(threads).toBeGreaterThan(diff)
  expect(threads).toBeLessThan(bar)
  // The full diff is this revision's, numbered as the node anchors; the
  // since-last-verdict diff is not, and offers no picks.
  expect(markup.slice(diff, threads)).toContain('onpick={threadsBlocked ? undefined : pickLine}')
  expect(markup.slice(diff, threads)).toContain('marks={threadMarks}')
  // A pick opens the composer, folded or not, before it is scrolled to.
  const pick = review.slice(review.indexOf('async function pickLine('))
  expect(pick.slice(0, pick.indexOf('\n  }\n'))).toContain('threadComposing = true')
  expect(markup.slice(threads)).toContain('bind:composing={threadComposing}')
  const since = markup.slice(markup.indexOf('diff={sinceReviewed.diff}'))
  expect(since.slice(0, since.indexOf('/>'))).not.toContain('onpick')
})

test('unresolved threads let a request for changes go without a note', () => {
  const conditions = review.slice(review.indexOf('const conditions = $derived('))
  expect(conditions.slice(0, conditions.indexOf('})\n'))).toContain('openThreads: unresolvedCount(threads)')
  // Read with the rest of the review, and again with it.
  expect(review.split('threads = d.threads ??').length - 1).toBe(2)
})

// #1198: the page's headings and banners are short labels; what they mean is
// one click away in a Help, as Settings does it.
const outgoing = readFileSync(new URL('../components/OutgoingPreview.svelte', import.meta.url), 'utf8')
const diffFiles = readFileSync(new URL('../components/DiffFiles.svelte', import.meta.url), 'utf8')
const shown = readFileSync(new URL('../components/ShownWork.svelte', import.meta.url), 'utf8')
const summaryRow = readFileSync(new URL('../components/ReviewSummary.svelte', import.meta.url), 'utf8')

test('explanations sit behind Help popovers, each labelled About <heading>, and none stay inline', () => {
  const sources = [markup, outgoing, diffFiles, shown].join('\n')
  for (const moved of [
    'what approval sends besides the commits',
    "'as the node will send it'",
    '· not approval',
    '<span class="note">Edits go back as a request for changes',
    'title="a fresh session is reading this review',
    '<b>· read from it just now; it checks the branch',
    "; decide there, or reload once it can be read</b>",
    'Summary <b>for you · not sent to the forge</b>',
    "'yours, in your words · leads the description'",
    '· not an account of work done ·',
  ]) {
    expect(sources).not.toContain(moved)
  }
  for (const label of [
    'About On the forge',
    'About Edit the diff',
    'About the reviewer',
    'About held by {nodeLabel(store.nodes, remoteOwner)}',
    'About Opener',
  ]) {
    expect(markup).toContain(`<Help label="${label}">`)
  }
  expect(summaryRow).toContain('<Help label="About Summary">')
  expect(outgoing).toContain('<Help label="About what the {noun} gets">As the node will send it.')
  expect(diffFiles).toContain('<Help label="About viewed">')
  expect(shown).toContain('<Help label="About proposals"')
  // State words stay visible.
  expect(markup).toContain("hint={closed ? 'as decided'")
  expect(markup).toContain('reviewing…{reviewerItem.since')
  expect(markup.split('held by {nodeLabel(store.nodes, remoteOwner)} <b>').length - 1).toBe(2)
  expect(outgoing).toContain("'composing…'")
})
