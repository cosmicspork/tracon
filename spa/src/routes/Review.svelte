<script lang="ts">
  import ReportReview from '../components/ReportReview.svelte'
  import Name from '../components/Name.svelte'
  import ReviewId from '../components/ReviewId.svelte'
  import { checksStatus, reviewerStatus } from '../lib/reviewStatus'
  import Diff from '../components/Diff.svelte'
  import DiffFiles from '../components/DiffFiles.svelte'
  import ReviewDiff from '../components/ReviewDiff.svelte'
  import ReviewThreads from '../components/ReviewThreads.svelte'
  import ReviewDependencyLinks from '../components/ReviewDependencies.svelte'
  import AfterPublication from '../components/AfterPublication.svelte'
  import { anywayReason, checkingLine, waitsOnLine } from '../lib/reviewDependencies'
  import { anchorAt, threadsOn, threadsBlockedReason, unresolvedCount, type Anchor, type Numbered, type ReviewThread } from '../lib/reviewThreads'
  import { splitDiff } from '../lib/diff'
  import { ViewedFiles } from '../lib/viewedFiles.svelte'
  import CommitMessage from '../components/CommitMessage.svelte'
  import OutgoingPreview from '../components/OutgoingPreview.svelte'
  import { Help, Placeholder, SectionHeader, Segmented, WordDiff } from '@tracon/ui/svelte'
  import { ICON } from '../lib/icons'
  import { agentForge, fieldList, forgeEdits } from '../lib/forgeEdits'
  import ReviewSummaryRow from '../components/ReviewSummary.svelte'
  import ShownWork from '../components/ShownWork.svelte'
  import CheckDetail from '../components/CheckDetail.svelte'
  import PublicationSteps from '../components/PublicationSteps.svelte'
  import PublicationPopover from '../components/PublicationPopover.svelte'
  import { fromView, latestProgress, stepCount, stepRows } from '../lib/publicationSteps'
  import { tick } from 'svelte'
  import CloseTask from '../components/CloseTask.svelte'
  import DirectPush from '../components/DirectPush.svelte'
  import type { BaseProtection } from '../lib/direct'
  import { api } from '../lib/api'
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { isNotFound } from '../lib/load'
  import { router } from '../lib/router.svelte'
  import { store } from '../lib/store.svelte'
  import { nodeLabel } from '../lib/nodes'
  import { autogrow } from '../lib/autogrow'
  import { renderMessage } from '../lib/markdown'
  import { surface } from '../lib/surface.svelte'
  import {
    reviewChecks,
    reviewVerdict,
    type CandidateEvidence,
    type OwnerDetail,
    type PinnedRequirements,
    type Review,
    type ReviewAuthorship,
    type CandidateCheckRun,
    type ChangeDraft,
    type ForgeState,
    type FollowUp,
    type ReviewIntent,
    type ReviewOutputs,
    type ReviewPublication,
    type ReviewRevisionRef,
    type SinceReviewed,
    type ShownWork as ShownWorkItem,
    type ReviewSummary as ReviewSummaryData,
    type AiFinding,
    type ReviewerView,
  } from '../lib/types'
  import { buildPatch, fileSection, openForEdit } from '../lib/patch'
  import { isNarrativeReport } from '../lib/reports'
  import { leaveAfterVerdict } from '../lib/verdict-nav'
  import { draftedMessage, draftForRevision, ReviewDraftSync, type DraftState } from '../lib/reviewDraft'
  import { droppedNote, proposedMessage as proposedCommitMessage, shipLine, shipping, shippedMessage } from '../lib/shipping'
  import type { ReviewCommit, ReviewDependencies, ReviewDraftFields } from '../lib/types'
  import {
    CLOSED_STATES,
    GENERATED_DETAILS,
    basisLabel,
    composerLabel,
    openerFor,
    lostOwner,
    ownersReviewer,
    publishedChange,
    draftControl,
    publishedLabel,
    rereadDelay,
    rereadPeer,
    rereadReviewer,
    WATCH_RENEW_MS,
    reviewerControl,
    startedHow,
    unavailable,
    unreachableReviewer,
  } from '../lib/verdicts'
  import { openAiRequest, sentReason, withFinding } from '../lib/reviewerChanges'
  import { failuresOf, killedOf, outcomeLabel, runDuration, runTone, runsSummary } from '../lib/checkRuns'
  import { dock } from '../lib/dock'

  let { id }: { id: string } = $props()

  let review = $state<Review | null>(null)
  /** The revision this screen is showing; the verdict names it. */
  let revision = $state<ReviewRevisionRef | null>(null)
  let stale = $state<string[]>([])
  /** The node that owns a review mirrored here; null when this node does. */
  let remoteOwner = $state<string | null>(null)
  let ownerDetail = $state<OwnerDetail | null>(null)
  let evidence = $state<CandidateEvidence | null>(null)
  let shownWork = $state<ShownWorkItem[]>([])
  /** The submitter's note, for you: one row under the forge text. */
  let summary = $state<ReviewSummaryData | null>(null)
  let authorship = $state<ReviewAuthorship | null>(null)
  let publication = $state<ReviewPublication | null>(null)
  /** Where the published request stands on the forge, as last followed. */
  let forgeState = $state<ForgeState | null>(null)
  let followUp = $state<FollowUp | null>(null)
  /** Whether the change it updates is a draft and why, as the node last knew it. */
  let changeDraft = $state<ChangeDraft | null>(null)
  /** For a push straight to the base: what protects it, as the forge said when this opened. */
  let protection = $state<BaseProtection | null>(null)
  /** Why no reviewer is reading it, as the node last found. */
  let reviewerReason = $state<string | null>(null)
  let reviewerStarting = $state(false)
  /** What became of the latest revision's reviewer, as the node last said. */
  let reviewerView = $state<ReviewerView | null>(null)
  let requirements = $state<PinnedRequirements | null>(null)
  /** The operator's review threads, as the node holding the review reads them. */
  let threads = $state<ReviewThread[]>([])
  /** What it publishes after and what publishes after it (`submit_review`'s `after`). */
  let dependencies = $state<ReviewDependencies | null>(null)
  /** The operator chose Approve anyway: the approval goes before what it waits on, saying so. */
  let approveAnyway = $state(false)
  /** The forge is being asked what the review opened without. */
  let forgeChecking = $state(false)
  const waitsOn = $derived(forgeChecking ? checkingLine(dependencies, review?.provider ?? '') : waitsOnLine(dependencies))
  /** Where the next thread goes: the composer's, or a line picked in the diff. */
  let threadAnchor = $state<Anchor>({ kind: 'general' })
  /** The thread composer is open: from `+ Thread`, or a line picked in the diff. */
  let threadComposing = $state(false)
  /** What changed since your last verdict, and which diff is showing. */
  let sinceReviewed = $state<SinceReviewed | null>(null)
  let diffView = $state<'since' | 'full'>('full')
  let reason = $state('')
  let title = $state('')
  let body = $state('')
  /** What approval sends to the forge, as the agent asked and you edit it. */
  let intent = $state<ReviewIntent>({ forge: {} })
  let describe = $state(false)
  let descTitle = $state('')
  let descBody = $state('')
  let commenting = $state(false)
  let comment = $state('')
  /**
   * Under `[review] generated_details` on the node that owns the review: a
   * description approval sends opens with `opener`, the agent's text
   * collapsed beneath it.
   */
  let generatedDetails = $state(false)
  let opener = $state('')
  /** The squashed commit's message, and what it was before you edited it. */
  let message = $state('')
  let proposedMessage = ''
  /**
   * Under `keep`: the message of each of the agent's commits open for
   * editing, by sha. A commit not here ships as the agent wrote it.
   */
  let commitMessages = $state<Record<string, string>>({})
  /** The branch a new change is pushed to. */
  let branchName = $state('')
  let busy = $state(false)
  /** An approval or a retry of one is publishing from this screen now. */
  let approving = $state(false)
  let error = $state<string | null>(null)
  /** Why the peer that owns this review would not start its reviewer, shown beside the control. */
  let reviewerRefusal = $state<string | null>(null)
  /** The change the operator opened by hand, while "Published at…" is open;
   * `null` while it is closed. */
  let reconcileChange = $state<string | null>(null)
  let loaded = $state(false)
  /** The node said there is no such review, as opposed to failing to say. */
  let missing = $state(false)
  /** Bumped by Retry to read the review again. */
  let attempt = $state(0)
  /** Unsent words, held by the node so another device or a reload finds them. */
  let draftSync: ReviewDraftSync | null = null
  let draftState = $state<DraftState>('clean')
  /** The draft on the screen was written against an earlier revision. */
  let draftFromEarlier = $state(false)
  /** The revision that draft was written against. */
  let draftRevision = $state<string | null>(null)
  /** The On the forge tab showing: Preview, Source (where it is edited) or Changes. */
  let forgeView = $state<'preview' | 'source' | 'changes'>('preview')
  /** What another device saved, while the two disagree. */
  let draftTheirs = $state<ReviewDraftFields | null>(null)
  /**
   * The squash message of a draft written against an earlier revision, held
   * aside rather than put over this revision's, until the operator chooses.
   */
  let draftMessage = $state<string | null>(null)
  /** The route this review was opened from; a verdict goes back to it. */
  let openedFrom: string | null = null
  const report = $derived(review && isNarrativeReport(review) ? review : null)

  /** One of the agent's commits' messages, as it wrote it. */
  function writtenMessage(c: ReviewCommit): string {
    return c.body?.trim() ? `${c.subject}\n\n${c.body.trim()}` : c.subject
  }

  /** The commit messages edited away from what the agent wrote, by sha. */
  function editedMessages(): Record<string, string> {
    const edited: Record<string, string> = {}
    for (const c of intent.commits ?? []) {
      const now = commitMessages[c.sha]
      if (now !== undefined && now.trim() !== writtenMessage(c).trim()) edited[c.sha] = now.trim()
    }
    return edited
  }

  function editCommit(c: ReviewCommit) {
    commitMessages = { ...commitMessages, [c.sha]: writtenMessage(c) }
  }

  function revertCommit(sha: string) {
    const { [sha]: _, ...rest } = commitMessages
    commitMessages = rest
  }

  $effect(() => {
    void id
    void attempt
    loaded = false
    missing = false
    error = null
    reviewerRefusal = null
    ownerLost = false
    pollFailures = 0
    openedFrom = router.previous
    draftSync?.stop()
    draftSync = null
    draftState = 'clean'
    draftFromEarlier = false
    draftRevision = null
    forgeView = 'preview'
    draftTheirs = null
    draftMessage = null
    expanded = null
    Promise.all([api.review(id), api.reviewDraft(id).catch(() => ({ draft: null }))])
      .then(([d, held]) => {
        review = d.review
        revision = d.revision
        stale = d.stale
        remoteOwner = d.remote_owner ?? null
        ownerDetail = d.owner_detail ?? null
        evidence = d.evidence
        shownWork = d.shown_work ?? []
        summary = d.summary ?? null
        authorship = d.authorship ?? null
        publication = d.publication ?? null
        forgeState = d.forge_state ?? null
        followUp = d.follow_up ?? null
        changeDraft = d.change_draft ?? null
        protection = d.protection ?? null
        reviewerReason = d.review_session_reason ?? null
        reviewerStarting = d.review_session_starting ?? false
        reviewerView = d.reviewer ?? null
        requirements = d.requirements
        threads = d.threads ?? []
        dependencies = d.dependencies ?? null
        forgeChecking = false
        if (d.forge_pending) askForge(id)
        approveAnyway = false
        threadAnchor = { kind: 'general' }
        threadComposing = false
        sinceReviewed = d.since_reviewed ?? null
        // A resubmission opens on what answered your feedback; the full diff
        // is one tap away.
        diffView = sinceReviewed?.diff ? 'since' : 'full'
        title = d.review.edited_title ?? d.review.title
        body = d.review.edited_body ?? d.review.body
        intent = d.intent ?? { forge: {} }
        describe = intent.forge.description !== undefined
        descTitle = intent.forge.description?.title ?? ''
        descBody = intent.forge.description?.body ?? ''
        commenting = intent.forge.comment !== undefined
        comment = intent.forge.comment ?? ''
        generatedDetails = d.generated_details ?? false
        opener = ''
        proposedMessage = proposedCommitMessage(intent)
        message = proposedMessage
        commitMessages = {}
        try {
          branchName = JSON.parse(d.review.target)?.branch ?? ''
        } catch {
          branchName = ''
        }
        // What the operator left here, on this device or another, comes back
        // over what the agent submitted.
        if (held.draft) {
          const applied = draftForRevision(held.draft, d.revision?.id, proposedMessage)
          applyDraft(applied.fields)
          draftFromEarlier = applied.fromEarlier
          draftRevision = applied.fromEarlier ? held.draft.revision_id : null
          draftMessage = squashing ? applied.staleMessage : null
        }
        draftSync = new ReviewDraftSync(id, d.revision?.id, (state) => {
          draftState = state
          draftTheirs = state === 'conflict' ? (draftSync?.conflict?.draft ?? {}) : null
        })
        draftSync.loaded(held.draft, draftFields())
        loaded = true
      })
      .catch((e) => {
        error = e instanceof Error ? e.message : String(e)
        missing = isNotFound(e)
        loaded = true
      })
    // Release on navigating away. The node's sweeper covers a client that
    // vanishes without getting here.
    return () => {
      if (!decided && !closed) void api.releaseReview(id).catch(() => {})
    }
  })

  let decided = $state(false)

  function draftFields(): ReviewDraftFields {
    return {
      reason,
      title,
      body,
      describe,
      descTitle,
      descBody,
      commenting,
      comment,
      message: draftedMessage(message, proposedMessage),
      branch: branchName,
      messages: editedMessages(),
      // Left out while empty, so a draft is what it was before openers.
      opener: opener || undefined,
    }
  }

  function applyDraft(d: ReviewDraftFields) {
    if (d.reason !== undefined) reason = d.reason
    if (d.title !== undefined) title = d.title
    if (d.body !== undefined) body = d.body
    if (d.describe !== undefined) describe = d.describe
    if (d.descTitle !== undefined) descTitle = d.descTitle
    if (d.descBody !== undefined) descBody = d.descBody
    if (d.commenting !== undefined) commenting = d.commenting
    if (d.comment !== undefined) comment = d.comment
    if (d.message !== undefined) message = d.message
    if (d.branch !== undefined) branchName = d.branch
    if (d.opener !== undefined) opener = d.opener
    // Written against an earlier revision, an edit of a commit this one no
    // longer has is dropped.
    if (d.messages !== undefined) {
      const listed = new Set((intent.commits ?? []).map((c) => c.sha))
      commitMessages = Object.fromEntries(Object.entries(d.messages).filter(([sha]) => listed.has(sha)))
    }
  }

  // Every change to what the operator is writing is saved to the node after
  // a pause; `draftSync` skips what it already sent.
  $effect(() => {
    const fields = draftFields()
    if (loaded) draftSync?.edit(fields)
  })

  function takeTheirs() {
    if (!draftSync) return
    applyDraft(draftSync.takeTheirs())
  }

  function keepMine() {
    void draftSync?.keepMine(draftFields())
  }

  /** Settle a squash message drafted against an earlier revision. */
  function settleDraftMessage(use: boolean) {
    if (use && draftMessage !== null) message = draftMessage
    draftMessage = null
  }

  // Editing the diff, desktop only. The phone directs; it does not edit.
  let editing = $state(false)
  // The editor is fetched when the operator asks to edit rather than on every
  // page load; the diff fetches CodeMirror itself, once it shows.
  let DiffEditor = $state<typeof import('../components/DiffEditor.svelte').default | null>(null)
  /** What the review opened without, asked of the forge now: where the
      reviews it publishes after stand, and what protects the base. Approval
      asks again itself, so this only keeps the page true. */
  function askForge(forId: string) {
    forgeChecking = true
    api
      .reviewForge(forId)
      .then((f) => {
        if (forId !== id) return
        if (f.dependencies !== undefined) dependencies = f.dependencies
        if (f.protection !== undefined) protection = f.protection
      })
      .catch(() => {
        /* the page keeps what following last saw */
      })
      .finally(() => {
        if (forId === id) forgeChecking = false
      })
  }

  let loadingFiles = $state(false)
  let fileError = $state<string | null>(null)
  /** path → { original: before the change, head: as submitted, now: edited } */
  let editable = $state<Map<string, { original: string; head: string; now: string }>>(new Map())
  /** The files the editor left out, shown read-only so the file list still reaches them. */
  let readOnly = $state<{ path: string; why: string }[]>([])

  // Keyed on the revision, not the commit: a resubmission may carry the same
  // commit, and an edit written against the revision it replaced is not an
  // edit of this one.
  const draftKey = $derived(
    review ? `tracon-edit-${review.id}-${revision?.id ?? review.head_sha}` : '',
  )
  const patch = $derived.by(() =>
    buildPatch(
      [...editable.entries()]
        .filter(([, f]) => f.now !== f.head)
        .map(([path, f]) => ({ path, before: f.head, after: f.now })),
    ),
  )
  const editedFiles = $derived([...editable.entries()].filter(([, f]) => f.now !== f.head).length)
  const publishing = $derived(review?.state === 'publishing')
  /** Decided and done: nothing on this screen is sent any more. */
  const closed = $derived(review !== null && (CLOSED_STATES as readonly string[]).includes(review.state))
  /** The latest publication step this tab heard for the review, from the stream. */
  const liveProgress = $derived(store.publications.get(id) ?? null)
  /** Where the latest publication stands: the stream's word or the record's, whichever is newer. */
  const progress = $derived(
    latestProgress(liveProgress, publication?.latest ? fromView(publication.latest, id) : null),
  )
  /** An attempt is running, here or approved on another device: its steps show in the decision area. */
  const publishingNow = $derived(approving || (progress?.outcome === 'in_progress' && !closed))
  /** Where the approval landed, when it reached the forge. */
  const landed = $derived(
    review?.state === 'approved'
      ? publishedChange(publication?.latest?.outcome === 'published' ? publication.latest.url : null) ??
          publishedChange(review.publish_result)
      : null,
  )
  const readiness = $derived(remoteOwner ? null : (publication?.readiness ?? null))
  /** The verdict whose reason is being written, if one is. */
  let composing = $state<'revise' | 'reject' | null>(null)
  let reasonInput = $state<HTMLTextAreaElement | null>(null)

  /** Open the reason composer for a verdict that needs one. */
  function compose(action: 'revise' | 'reject') {
    composing = action
    queueMicrotask(() => reasonInput?.focus())
  }

  /** The AI reviewer's findings in the composer, each ticked while its item is in the text. */
  let aiFindings = $state<{ finding: AiFinding; on: boolean }[] | null>(null)

  /** Open Request changes on the AI reviewer's summary and findings, for you to edit and send. */
  function requestTheseChanges() {
    if (!verdict) return
    const findings = verdict.findings ?? []
    const opened = openAiRequest(reason, { summary: verdict.summary, findings, at: verdict.at_ms })
    reason = opened.text
    aiFindings = findings.map((finding, i) => ({ finding, on: opened.ticked[i] }))
    compose('revise')
  }

  function tickFinding(i: number, on: boolean) {
    if (!aiFindings) return
    aiFindings[i].on = on
    reason = withFinding(
      reason,
      aiFindings[i].finding,
      on,
      aiFindings.map((f) => f.finding),
    )
  }

  function closeComposer() {
    composing = null
    aiFindings = null
  }

  /** Fetch each reviewed file as submitted and rebuild what it changed from. */
  async function startEditing() {
    if (!review) return
    editing = true
    loadingFiles = true
    fileError = null
    try {
      DiffEditor ??= (await import('../components/DiffEditor.svelte')).default
    } catch (e) {
      fileError = e instanceof Error ? e.message : String(e)
      loadingFiles = false
      return
    }
    if (editable.size > 0) {
      loadingFiles = false
      return
    }
    const next = new Map<string, { original: string; head: string; now: string }>()
    const left: { path: string; why: string }[] = []
    try {
      let drafts: Record<string, string> = {}
      try {
        drafts = JSON.parse(localStorage.getItem(draftKey) ?? '{}')
      } catch {
        /* blocked or corrupt storage: start from the submitted text */
      }
      for (const f of files) {
        if (stale.includes(f.path)) {
          left.push({ path: f.path, why: 'changed since submit' })
          continue
        }
        const got = await api.reviewFile(id, f.path)
        // Without a base the change cannot be shown, so the file is shown
        // read-only rather than opened with a guess.
        const opened = openForEdit(got.text, fileSection(review.diff, f.path))
        if ('why' in opened) {
          left.push({ path: f.path, why: opened.why })
          continue
        }
        next.set(f.path, { ...opened, now: drafts[f.path] ?? opened.head })
      }
      editable = next
      readOnly = left
    } catch (e) {
      fileError = e instanceof Error ? e.message : String(e)
    } finally {
      loadingFiles = false
    }
  }

  function onFileChange(path: string, text: string) {
    const f = editable.get(path)
    if (!f) return
    editable.set(path, { ...f, now: text })
    editable = new Map(editable)
    // An unsent edit is the one piece of state the node does not hold, so it
    // is kept where it is least likely to be lost.
    try {
      const drafts: Record<string, string> = {}
      for (const [p, v] of editable) if (v.now !== v.head) drafts[p] = v.now
      if (Object.keys(drafts).length) localStorage.setItem(draftKey, JSON.stringify(drafts))
      else localStorage.removeItem(draftKey)
    } catch {
      /* blocked storage: the edit still stands in this tab */
    }
  }

  function discardEdits() {
    editable = new Map([...editable].map(([p, f]) => [p, { ...f, now: f.head }]))
    try {
      localStorage.removeItem(draftKey)
    } catch {
      /* nothing to clear */
    }
    editing = false
  }

  const target = $derived.by(() => {
    try {
      return JSON.parse(review?.target ?? 'null')
    } catch {
      return null
    }
  })
  const noun = $derived(review?.provider === 'gitlab' ? 'merge request' : 'pull request')
  /** The open change this review updates, or null when it opens a new one. */
  const change = $derived<{ number: number; url: string } | null>(target?.change ?? null)
  /** The forge had no branches: approval pushes the base itself and opens no change. */
  const initial = $derived(target?.initial === true)
  /** Approval fast-forwards the base itself and opens no change. */
  const direct = $derived(target?.direct === true)
  /** The fork the branch is pushed to, when the change is opened on another repository. */
  const fork = $derived<string | null>(
    typeof target?.head_project === 'string' &&
      target.head_project.toLowerCase() !== String(target?.project ?? '').toLowerCase()
      ? target.head_project
      : null,
  )
  /**
   * Whether the review's title and body are only your summary. They describe
   * a new change when it has no description of its own, as every review did
   * before a revision could say otherwise.
   */
  const summaryOnly = $derived(change !== null || describe)
  /**
   * Which description the opener goes above, under generated details: the
   * new change's body or the description replacing the change's. Null when
   * approval sends none, or the setting is off.
   */
  const opening = $derived(openerFor(generatedDetails && !closed, { change: change !== null, initial, describe }))
  const conditions = $derived({
    busy,
    publishing,
    stale,
    reason,
    readiness,
    openThreads: unresolvedCount(threads),
    waitsOn: approveAnyway ? null : waitsOn,
    opener: opening
      ? {
          required: true,
          text: opener,
          // A peer's review takes the opener written here: the verdict
          // carries it to the owner, which composes the description.
          where: surface.phone ? 'the desktop' : null,
        }
      : null,
  })
  const approveBlocked = $derived(unavailable('approve', conditions))
  // Request changes and Reject send the reason box as it stands.
  const reviseBlocked = $derived(unavailable('revise', conditions))
  const rejectBlocked = $derived(unavailable('reject', conditions))
  /** Whether the reviewed tree ships as one commit rather than the agent's. */
  const squashing = $derived(intent.squash_onto !== undefined)
  /** Under `keep`: the commit messages you changed, by sha. */
  const reworded = $derived.by(editedMessages)
  /** Whether you can change the commit messages here. */
  const rewordable = $derived(!squashing && !remoteOwner && !closed && !surface.phone)
  const outputs = $derived<ReviewOutputs>({
    description: describe ? { title: descTitle, body: descBody } : undefined,
    comment: commenting && comment.trim() ? comment : undefined,
    draft: change === null ? intent.forge.draft : undefined,
    commit:
      squashing && (intent.forge.commit !== undefined || message.trim() !== proposedMessage)
        ? message.trim()
        : undefined,
    branch:
      change === null && !initial && !direct && branchName.trim() && branchName.trim() !== target?.branch
        ? branchName.trim()
        : undefined,
    messages: !squashing && Object.keys(reworded).length ? reworded : undefined,
  })
  /**
   * Whether the agent's own commit ships, and which signatures a new one
   * drops, judged by the message the node will squash with: only an edited
   * commit message changes it.
   */
  const ships = $derived(shipping(intent, shippedMessage(outputs, intent), reworded))
  const diffFiles = $derived(splitDiff(review?.diff ?? ''))
  /** The files as Edit the diff lists them, editable or shown read-only, in the diff's order. */
  const editItems = $derived.by(() => {
    const listed = new Set([...editable.keys(), ...readOnly.map((r) => r.path)])
    const inDiff = diffFiles.filter((d) => listed.has(d.path))
    const rest = [...listed].filter((p) => !inDiff.some((d) => d.path === p))
    return [
      ...inDiff.map((d) => ({ path: d.path, added: d.added, removed: d.removed, counted: d.added + d.removed > 0 })),
      ...rest.map((path) => ({ path, added: 0, removed: 0, counted: false })),
    ]
  })
  /**
   * The files the reader has marked viewed on this revision, kept on this
   * device. Their own progress through the change: never approval.
   */
  const viewed = $derived(
    review && !isNarrativeReport(review)
      ? new ViewedFiles(review.id, revision?.id ?? review.head_sha, diffFiles)
      : undefined,
  )
  /** Why threads cannot be opened or changed here, or null when they can. */
  const threadsBlocked = $derived(
    threadsBlockedReason({
      closed,
      remoteOwner: remoteOwner ? nodeLabel(store.nodes, remoteOwner) : null,
      ownerFetched: ownerDetail?.state === 'fetched',
    }),
  )
  /** The number of the revision on screen, as a thread written on it says. */
  const revisionNumber = $derived(threads.find((t) => t.revision_id === revision?.id)?.revision ?? null)
  /**
   * A line number picked in the full diff starts a thread there, or extends
   * the one being written into a range. The since-last-verdict diff is
   * numbered against the last verdict, not this revision, so it offers none.
   */
  async function pickLine(line: Numbered) {
    threadAnchor = anchorAt(line, threadAnchor) ?? threadAnchor
    threadComposing = true
    await tick()
    document.querySelector('[aria-label="new thread"]')?.scrollIntoView({ block: 'center', behavior: 'smooth' })
  }
  /**
   * How many threads a line of the full diff carries, to mark it. Derived
   * from the threads and the revision, so a new thread or another revision
   * hands the diff a new function and its marks follow.
   */
  const threadMarks = $derived.by(() => {
    const all = threads
    const rev = revision?.id
    return (line: Numbered) => threadsOn(all, line, rev).length
  })
  const files = $derived.by(() => {
    try {
      return JSON.parse(review?.files ?? '[]') as { path: string; blob: string }[]
    } catch {
      return []
    }
  })
  const verdict = $derived(review ? reviewVerdict(review) : null)
  const checks = $derived(review ? reviewChecks(review) : [])
  /** Checks the node tried to run on an external candidate and could not. */
  const unrun = $derived(checks.find((c) => c.outcome === 'could_not_run'))
  /** A reviewer is waiting on them: only when the channel binds a review model. */
  const reviewerWaits = $derived(reviewerReason?.startsWith('waiting for') ?? false)
  const session = $derived(review?.session_id ? store.sessions.get(review.session_id) : undefined)
  const reviewer = $derived(review?.review_session_id ? store.sessions.get(review.review_session_id) : undefined)
  /** The change's draft state and the button beside it; only its owner marks it. */
  const drafting = $derived(draftControl(changeDraft, (session?.turn_active ?? 0) > 0))
  // The reviewer's id and state alone: the session row changes on every
  // update it streams, and the poll below must not be put off by each one.
  const liveReviewerId = $derived(reviewer?.id)
  const liveReviewerState = $derived(reviewer?.state)
  const control = $derived(
    review ? reviewerControl(review.state, ownersReviewer(remoteOwner, ownerDetail, reviewerView), reviewerStarting) : null,
  )
  /** Why a peer's review offers no reviewer control: its owner starts one and cannot be read. */
  const reviewerAway = $derived(
    review && remoteOwner ? unreachableReviewer(review.state, remoteOwner, ownerDetail, nodeLabel(store.nodes, remoteOwner)) : null,
  )
  /** The verdict on the card is on an earlier revision than this one. */
  const verdictRevision = $derived(
    reviewerView?.verdict_revision != null && reviewerView.verdict_revision !== reviewerView.revision
      ? reviewerView.verdict_revision
      : null,
  )
  /** The status line's checks item: the node's runs, else the review's own record of them. */
  /** The checks chip's glyph and its colour, by the checks' tone. */
  const CHECK_ICON: Record<string, string> = { ok: ICON.passed, bad: ICON.failed, running: ICON.ring_or_spinner }
  const CHECK_TONE: Record<string, string> = { ok: 'ok', bad: 'crit', running: 'run' }
  const checkStatus = $derived(checksStatus(evidence?.checks ?? [], checks, reviewerWaits))
  /** The status line's reviewer item: its verdict, a reviewer at work, or the control that starts one. */
  const reviewerItem = $derived(
    review
      ? reviewerStatus(control, verdict, {
          away: reviewerAway,
          peerReading: remoteOwner !== null && ownerDetail?.state !== 'fetched' && review.review_session_id !== null,
        })
      : null,
  )
  /** The task the review was captured against, or the session's: only when there is one. */
  const taskId = $derived(requirements?.id ?? session?.work_item_id ?? null)
  /** Which status item is open to its detail under the header, if one is. */
  let expanded = $state<'checks' | 'task' | 'docs' | null>(null)
  function expand(item: 'checks' | 'task' | 'docs') {
    expanded = expanded === item ? null : item
  }
  /** Review again replaces the verdict shown; it asks first. */
  let confirmingAgain = $state(false)
  // A reviewer that ends, or one the node had not recorded yet, is read
  // again, so its verdict or its failure shows without a reload.
  /** Polls in a row that failed: each schedules the next, further off. */
  let pollFailures = $state(0)
  /** A poll of a peer's running reviewer lost its owner: read on until it answers. */
  let ownerLost = $state(false)
  $effect(() => {
    const when = rereadPeer(
      remoteOwner !== null,
      rereadReviewer(
        control,
        reviewerView,
        reviewerStarting,
        liveReviewerId && liveReviewerState ? { id: liveReviewerId, state: liveReviewerState } : null,
      ),
      ownerLost,
      reviewerAway,
    )
    if (!when) return
    const delay = rereadDelay(when, pollFailures)
    if (delay === 0) {
      void refreshReviewer()
    } else {
      const t = setTimeout(() => void refreshReviewer(), delay)
      return () => clearTimeout(t)
    }
  })
  // A peer's review is watched while this page is open: its owner pushes
  // what changes, and the page reads it again from what this node holds.
  const pushedAt = $derived(store.reviewPushes.get(id))
  $effect(() => {
    if (pushedAt === undefined) return
    void reread()
  })
  $effect(() => {
    if (!loaded || !remoteOwner) return
    const t = setInterval(() => {
      void api
        .watchReview(id)
        .then(async (w) => {
          // The watch lapsed or the owner went away: read again, which
          // watches anew or says the owner can't be reached.
          if (!w.watching) ownerLost = lostOwner(await reread(), ownerDetail)
        })
        .catch(() => {})
    }, WATCH_RENEW_MS)
    return () => clearInterval(t)
  })
  /** What the agent asked the forge to get: what Clear edits puts back. */
  const agentText = $derived(review ? agentForge(review, intent.forge) : null)
  /** The forge fields you changed from the agent's text, each with its before and after. */
  const forgeChanged = $derived(
    agentText ? forgeEdits({ title, body, describe, descTitle, descBody, commenting, comment }, agentText) : [],
  )
  /**
   * The commit messages and branch you changed, each with its before and
   * after: they go to the forge with the text, so they count toward edited
   * and Clear edits too (#1194).
   */
  const commitChanged = $derived.by(() => {
    const edits: { field: string; before: string; after: string }[] = []
    for (const c of intent.commits ?? []) {
      const now = reworded[c.sha]
      if (now !== undefined) edits.push({ field: `message of ${c.sha.slice(0, 8)}`, before: writtenMessage(c), after: now })
    }
    if (squashing && !remoteOwner && message.trim() !== proposedMessage) {
      edits.push({ field: 'commit message', before: proposedMessage, after: message.trim() })
    }
    if (outputs.branch !== undefined) edits.push({ field: 'branch', before: target?.branch ?? '', after: outputs.branch })
    return edits
  })
  /** Anything approval sends that you changed from what the agent asked. */
  const anyEdited = $derived(forgeChanged.length > 0 || commitChanged.length > 0)
  /** The revision an earlier draft was written on, by number where a thread names it. */
  const draftRevisionLabel = $derived.by(() => {
    const n = threads.find((t) => t.revision_id === draftRevision)?.revision
    return n != null ? `revision ${n}` : 'an earlier revision'
  })

  /**
   * Put every forge field and its toggle back to the agent's text. The draft
   * sync saves that like any edit, so the other devices and a reload see it
   * cleared. Edited commit messages and the branch go back too, since they
   * count toward edited (#1194).
   */
  function clearEdits() {
    if (!agentText) return
    title = agentText.title
    body = agentText.body
    describe = agentText.describe
    descTitle = agentText.descTitle
    descBody = agentText.descBody
    commenting = agentText.commenting
    comment = agentText.comment
    commitMessages = {}
    message = proposedMessage
    branchName = target?.branch ?? ''
  }
  const authoritativeChecks = $derived(evidence?.checks ?? [])
  /** The run whose detail is open, if one is. */
  let openRun = $state<CandidateCheckRun | null>(null)
  /** Failed runs the operator folded away; a failed run opens unfolded. */
  let folded = $state<Set<string>>(new Set())

  function fold(id: string) {
    const next = new Set(folded)
    if (next.has(id)) next.delete(id)
    else next.add(id)
    folded = next
  }

  /** What a failed run says failed: how it was killed, when it was, then its
   * recorded failures, else the end of its log. */
  function whatFailed(run: CandidateCheckRun): string {
    const killed = killedOf(run)
    const said = failuresOf(run) || run.log.trimEnd().split('\n').slice(-12).join('\n')
    return killed && !said.includes(killed) ? `${killed}\n${said}` : said
  }

  /**
   * How the diff reads a file whole for the lines a hunk leaves out: from
   * what the revision pinned, never the worktree. `from`, for the diff since
   * the last verdict, is the revision that diff starts from.
   */
  function pinnedContext(from?: string) {
    return async (path: string) => {
      const got = await api.reviewContext(id, path, from)
      if (got.base.text === null && got.head.text === null) {
        throw new Error(got.head.why ?? got.base.why ?? 'neither side of the file could be read')
      }
      return { base: got.base.text, head: got.head.text }
    }
  }

  // An attempt approved on another device, or before this page was opened,
  // ends here as it ends there: the review is read again once it settles.
  let followed: string | null = null
  $effect(() => {
    const p = liveProgress
    if (!p || approving || p.outcome === 'in_progress') return
    const key = `${p.id}:${p.outcome}:${p.step}`
    if (key === followed) return
    followed = key
    void reread()
  })

  /** After a publish, the link it landed on stays in view for this long before the page moves on. */
  const PUBLISHED_BEAT_MS = 1500

  /** Leave the decided review, after a beat on the published link when the steps were showing. */
  async function leavePublished(published: string | undefined, sessionId: string | null) {
    if (published && liveProgress?.outcome === 'published') {
      await new Promise((r) => setTimeout(r, PUBLISHED_BEAT_MS))
    }
    leaveAfterVerdict(router, {
      reviewId: id,
      from: openedFrom,
      fallback: published && sessionId ? `/sessions/${sessionId}` : '/',
    })
  }

  async function decide(verdict: 'approve' | 'reject' | 'revise') {
    if (!review || publishing) return
    busy = true
    error = null
    draftSync?.stop()
    if (verdict === 'approve') {
      // The steps shown are this attempt's, never an earlier one's.
      store.forgetPublication(id)
      approving = true
    }
    try {
      decided = true
      const res = await api.decideReview(id, {
        verdict,
        // Sent on from the AI review, it stays marked as such.
        // An approval before what it waits on says so; the node keeps it as
        // the verdict's reason.
        reason: verdict === 'approve' ? (approveAnyway ? anywayReason(dependencies) : undefined) : sentReason(reason),
        title: verdict === 'approve' ? title : undefined,
        body: verdict === 'approve' ? body : undefined,
        // A mirrored review's outputs are the owner's revision's own; this
        // screen never read them, so it sends no edit of them.
        outputs: verdict === 'approve' && !remoteOwner ? outputs : undefined,
        // The node composes the published description from it; it never
        // takes one already wrapped.
        opener: verdict === 'approve' && opening ? opener : undefined,
        // An edit is a request for changes, never an approval of something
        // the operator changed: the agent applies it and resubmits.
        patch: verdict === 'revise' && patch ? patch : undefined,
        // What this screen is showing. If the agent resubmitted while the
        // verdict was being written, the node refuses it rather than
        // applying it to a screen that was never read. The revision is the
        // identity that carries: a resubmission may repeat the commit with
        // different requirements or prose.
        head_sha: review.head_sha,
        revision_id: revision?.id,
      })
      if (verdict !== 'approve') {
        try {
          localStorage.removeItem(draftKey)
        } catch {
          /* nothing to clear */
        }
      }
      await store.refetch()
      // The outcome is on the review and on the session, so a verdict that
      // finishes after the operator has gone to read something else leaves
      // them there rather than hauling them back.
      await leavePublished(res.published, review.session_id)
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
      // Nothing was decided, so what was written is still a draft.
      draftSync?.resume()
      draftSync?.edit(draftFields())
      // A refused approval may have left a publication record; show how it
      // ended and what can be done, not only the error.
      if (verdict === 'approve') await reread()
    } finally {
      busy = false
      approving = false
    }
  }

  /** The review and its publication record, as they stand now; false when it could not be read. */
  async function reread(): Promise<boolean> {
    try {
      const d = await api.review(id)
      review = d.review
      ownerDetail = d.owner_detail ?? null
      publication = d.publication ?? null
      forgeState = d.forge_state ?? null
      followUp = d.follow_up ?? null
      changeDraft = d.change_draft ?? null
      reviewerReason = d.review_session_reason ?? null
      reviewerStarting = d.review_session_starting ?? false
      reviewerView = d.reviewer ?? null
      threads = d.threads ?? threads
      dependencies = d.dependencies ?? dependencies
      return true
    } catch {
      /* the error already shown is the one that matters */
      return false
    }
  }

  /** The reviewer alone, as it stands now: what the page polls while one runs. A review decided meanwhile is read again whole. */
  async function refreshReviewer() {
    if (!review) return
    // A peer's reviewer is the owner's to report: read the review from it
    // again. One that fails, or finds the owner gone, is asked again later.
    if (remoteOwner) {
      ownerLost = lostOwner(await reread(), ownerDetail)
      pollFailures = ownerLost ? pollFailures + 1 : 0
      return
    }
    try {
      const d = await api.reviewSession(id)
      if (d.state !== review.state) {
        await reread()
        return
      }
      review = { ...review, review_session_id: d.review_session_id, ai_verdict_json: d.ai_verdict_json }
      reviewerReason = d.review_session_reason ?? null
      reviewerStarting = d.review_session_starting
      reviewerView = d.reviewer
      pollFailures = 0
    } catch {
      // Asked again on the next poll, a little later each time.
      pollFailures++
    }
  }

  /** Mark the change ready for review, or turn it back into a draft, on the forge. */
  async function markReady(ready: boolean) {
    busy = true
    error = null
    try {
      changeDraft = (await api.markReviewReady(id, ready, remoteOwner ?? '')).change_draft
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
    } finally {
      busy = false
    }
  }

  /** Start a fresh reviewer on this review; the node says why when none starts. */
  async function startReviewer() {
    if (!review) return
    busy = true
    error = null
    reviewerRefusal = null
    try {
      await api.startReviewer(id, remoteOwner ? revision?.id : undefined)
      await store.refetch()
    } catch (e) {
      // The owner's refusal is about its reviewer, so it is shown there.
      const message = e instanceof Error ? e.message : String(e)
      if (remoteOwner) reviewerRefusal = message
      else error = message
    } finally {
      busy = false
      await reread()
    }
  }

  /** Retry the latest publication exactly as it was approved. Not a second
   * approval: nothing on this screen is sent, the node reads what was
   * approved back from its journal. */
  async function retry() {
    const latest = publication?.latest
    if (!review || !latest) return
    busy = true
    error = null
    store.forgetPublication(id)
    approving = true
    try {
      decided = true
      const res = await api.recoverPublication(id, latest.id)
      await store.refetch()
      await leavePublished(res.published, review.session_id)
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
      await reread()
    } finally {
      busy = false
      approving = false
    }
  }

  /** Settle the latest publication as published at the change the operator
   * opened by hand. The node checks it against the forge, and refuses a
   * change that is not exactly this publication's. */
  async function reconcile() {
    const latest = publication?.latest
    const change = reconcileChange?.trim()
    if (!review || !latest || !change) return
    busy = true
    error = null
    try {
      decided = true
      const res = await api.reconcilePublication(id, latest.id, change, remoteOwner ?? '')
      reconcileChange = null
      await store.refetch()
      leaveAfterVerdict(router, {
        reviewId: id,
        from: openedFrom,
        fallback: res.published && review.session_id ? `/sessions/${review.session_id}` : '/',
      })
    } catch (e) {
      error = e instanceof Error ? e.message : String(e)
      await reread()
    } finally {
      busy = false
    }
  }

  const draftLine = $derived(
    draftState === 'saving'
      ? 'saving draft…'
      : draftState === 'saved'
        ? 'draft saved'
        : draftState === 'unsaved'
          ? 'draft not saved · the node could not be reached; it saves on your next edit'
          : '',
  )

  const CLOSED_LABEL: Record<string, string> = {
    approved: 'Approved',
    rejected: 'Rejected',
    acknowledged: 'Acknowledged',
    gone: 'Closed',
  }

  const OUTCOME: Record<string, string> = {
    not_attempted: 'publication not attempted',
    failed: 'publication failed',
    uncertain: 'publication outcome unknown',
  }
  const settled = $derived(
    publication?.latest && review && ['new', 'claimed', 'publishing'].includes(review.state)
      ? OUTCOME[publication.latest.outcome]
        ? publication.latest
        : null
      : null,
  )
  /** The publish pop-over on the Approve button: opened by an attempt this
      page sees running, hidden by its ×, and left open on an attempt that
      ended without publishing until it is closed. */
  let popShown = $state(false)
  let popHidden = $state(false)
  $effect(() => {
    if (publishingNow && !remoteOwner && !popShown) {
      popShown = true
      popHidden = false
    }
  })
  const popEnded = $derived(popShown && !publishingNow ? settled : null)
  const popOpen = $derived(popShown && !popHidden && (publishingNow || popEnded !== null))
  const popCount = $derived(progress ? stepCount(stepRows(progress, Date.now())) : null)
  function hidePop() {
    if (publishingNow) popHidden = true
    else popShown = false
  }
</script>

{#if !loaded}
  <Placeholder shape="detail" what="the review" />
{:else if !review && missing}
  <div class="banner crit">not found <b>· {error ?? 'no such review'}</b></div>
{:else if !review}
  <div class="banner crit" role="alert">
    Could not load this review <b>· {error}</b>
    <button class="lnk" onclick={() => attempt++}>Retry</button>
  </div>
{:else if report}
  <ReportReview {report} />
{:else}
  <div
    class="head"
    class:stale={!closed && stale.length > 0}
    class:approved={review.state === 'approved'}
    class:closed={closed && review.state !== 'approved'}
    class:revising={!closed && stale.length === 0 && review.state === 'revising'}
  >
    <span class="bar"></span>
    <span class="mono">{formatAge(review.created_ms, clock.now)}</span>
    <span class="t">
      <em>{closed ? CLOSED_LABEL[review.state] : stale.length > 0 ? 'Changed since submit' : review.state === 'revising' ? 'Changes requested' : 'Review'}</em>
      {title || review.title}
      <small
        ><ReviewId kind={review.kind === 'report' ? 'report' : 'review'} id={review.id} /> · {files.length} files · +{review.added} −{review.removed} · {review.channel}</small
      >
    </span>
    {#if landed}
      <a class="pr" href={landed.url} target="_blank" rel="noreferrer">{publishedLabel(review.provider, landed, forgeState)}</a>
    {/if}
  </div>
  <ReviewDependencyLinks {dependencies} checking={forgeChecking} />
  {#if landed}<AfterPublication reviewId={review.id} forge={forgeState} bind:followUp />{/if}

  <!-- Who checked this, in one line under the title: checks, reviewer, task,
       model and who submitted it, each only when it has something to say.
       Each opens to its detail beneath. -->
  <div class="status" aria-label="Review status">
    {#if checkStatus.expands}
      <button type="button" class="chip solid" aria-expanded={expanded === 'checks'} onclick={() => expand('checks')}
        ><span class="i {CHECK_TONE[checkStatus.tone] ?? ''}" aria-hidden="true">{CHECK_ICON[checkStatus.tone] ?? ICON.check}</span>{checkStatus.label}<span class="chev" aria-hidden="true">{expanded === 'checks' ? ICON.fold_open : ICON.fold_closed}</span></button
      >
    {:else}
      <span class="chip solid" title={checkStatus.why}><span class="i" aria-hidden="true">{ICON.check}</span>{checkStatus.label}</span>
    {/if}
    {#if reviewerItem}
      {#if reviewerItem.kind === 'reviewing'}
        <span class="chip solid"><span class="i" aria-hidden="true">{ICON.subagent}</span>reviewing…{reviewerItem.since ? ` ${formatAge(reviewerItem.since, clock.now)}` : ''}</span>
        <Help label="About the reviewer">A fresh session is reading this review. Its verdict lands here; yours decides.</Help>
      {:else if reviewerItem.kind === 'away'}
        <span class="chip solid"><span class="i" aria-hidden="true">{ICON.subagent}</span>{reviewerItem.note}</span>
      {:else if reviewerItem.kind === 'no_model'}
        <span class="chip solid"><span class="i" aria-hidden="true">{ICON.subagent}</span>no review model on {review.channel}</span>
        <a class="lnk" href="/settings#channels">Settings → Channels</a>
      {:else if reviewerItem.kind === 'verdict'}
        <span
          class="chip solid"
          class:ok={verdict?.verdict === 'approve'}
          class:crit={verdict?.verdict !== 'approve'}
          title={[verdict?.model, startedHow(reviewerView?.started_by)].filter(Boolean).join(' · ')}
          ><span class="i" aria-hidden="true">{ICON.subagent}</span>{reviewerItem.label}{reviewerItem.action === 'stale'
            ? ` · revision ${reviewerItem.revision ?? 'earlier'}`
            : ''}</span
        >
        {#if reviewerItem.action === 'stale'}
          <button class="btn" disabled={busy} onclick={startReviewer}>Review this revision</button>
        {:else if reviewerItem.action === 'again'}
          {#if confirmingAgain}
            <span class="dim">A new reviewer replaces the verdict shown.</span>
            <button class="btn" disabled={busy} onclick={() => { confirmingAgain = false; void startReviewer() }}>Review again</button>
            <button class="lnk" disabled={busy} onclick={() => (confirmingAgain = false)}>Keep this verdict</button>
          {:else}
            <button class="lnk" disabled={busy} onclick={() => (confirmingAgain = true)}>Review again…</button>
          {/if}
        {/if}
      {:else if reviewerItem.kind === 'start'}
        <button class="btn" disabled={busy} onclick={startReviewer}>Start reviewer</button>
        {#if reviewerItem.note}<span class="dim">{reviewerItem.note}</span>{/if}
      {:else if reviewerItem.kind === 'retry'}
        <button class="btn" disabled={busy} onclick={startReviewer}>Retry reviewer</button>
        <span class="dim">{reviewerItem.reason}</span>
      {:else if reviewerItem.kind === 'stale'}
        <span class="chip solid"><span class="i" aria-hidden="true">{ICON.subagent}</span>verdict on revision {reviewerItem.revision ?? 'an earlier one'}</span>
        <button class="btn" disabled={busy} onclick={startReviewer}>Review this revision</button>
      {/if}
    {/if}
    {#if taskId}
      {#if requirements}
        <span class="chip solid"
          ><span class="i" aria-hidden="true">{ICON.plan_update}</span>task <Name kind="task" id={taskId} href="/tasks/{taskId}" /><button
            type="button"
            class="chev fold"
            aria-expanded={expanded === 'task'}
            aria-label={expanded === 'task' ? 'hide the requirements' : 'show the requirements'}
            onclick={() => expand('task')}>{expanded === 'task' ? ICON.fold_open : ICON.fold_closed}</button
          ></span
        >
      {:else}
        <span class="chip solid"><span class="i" aria-hidden="true">{ICON.plan_update}</span>task <Name kind="task" id={taskId} href="/tasks/{taskId}" /></span>
      {/if}
    {/if}
    {#if evidence?.demonstrations.length}
      <button type="button" class="chip solid" aria-expanded={expanded === 'docs'} onclick={() => expand('docs')}
        ><span class="i" aria-hidden="true">{ICON.read}</span>docs {evidence.demonstrations.length}<span class="chev" aria-hidden="true">{expanded === 'docs' ? ICON.fold_open : ICON.fold_closed}</span></button
      >
    {/if}
    {#if session}
      <span class="chip solid"><span class="i" aria-hidden="true">{ICON.thought_or_model}</span>{session.model} · {session.phase}</span>
    {/if}
    {#if review.session_id}
      <span class="chip solid"><span class="i" aria-hidden="true">{ICON.execute}</span>session <Name kind="session" id={review.session_id} href="/sessions/{review.session_id}" /></span>
    {:else}
      <span class="chip solid"><span class="i" aria-hidden="true">{ICON.execute}</span>submitted by {review.lane ?? 'an external agent'}</span>
    {/if}
  </div>
  {#if checkStatus.why}
    <div class="note dim" aria-label="Why no checks ran">{checkStatus.why}</div>
  {/if}
  {#if reviewerRefusal}
    <div class="note">{reviewerRefusal}</div>
  {/if}
  {#if expanded === 'checks'}
    <div class="expand" aria-label="Checks">
      {#if authoritativeChecks.length}
        <p class="runs-said" class:bad={checkStatus.tone === 'bad'}>{runsSummary(authoritativeChecks)}</p>
        <ul class="runs">
          {#each authoritativeChecks as run (run.id)}
            {@const tone = runTone(run)}
            {@const failed = tone === 'bad' ? whatFailed(run) : ''}
            <li>
              <div class="run">
                <button class="line" type="button" aria-haspopup="dialog" onclick={() => (openRun = run)}>
                  <span class="dot {tone}" aria-label={outcomeLabel(run)}></span>
                  <code>{run.command ?? 'command not recorded'}</code>
                  <span class="dur">{tone === 'bad' ? `${outcomeLabel(run)} · ` : ''}{runDuration(run)}</span>
                </button>
                {#if failed}
                  <button
                    class="lnk fold"
                    type="button"
                    aria-expanded={!folded.has(run.id)}
                    aria-label={folded.has(run.id) ? 'show what failed' : 'hide what failed'}
                    onclick={() => fold(run.id)}>{folded.has(run.id) ? '▸' : '▾'}</button
                  >
                {/if}
              </div>
              {#if failed && !folded.has(run.id)}
                <pre class="failures" aria-label="what failed">{failed}</pre>
              {/if}
            </li>
          {/each}
        </ul>
      {:else if unrun}
        <p class="missing">{unrun.tail}</p>
      {:else}
        <!-- The review's older record of the same checks. -->
        <div class="checks">
          {#each checks as c, index (index)}{@const running = c.outcome === 'running'}<span class="chip" class:ok={c.ok} class:bad={!c.ok && !running} title={c.ok ? undefined : c.tail}>{c.ok ? '✓' : running ? '…' : '✗'} <code>{c.command}</code>{running ? ' · running' : ` · ${Math.round(c.ms / 1000)}s`}</span>{/each}
        </div>
      {/if}
    </div>
  {:else if expanded === 'task' && requirements}
    <div class="expand" aria-label="Requirements">
      <b>{requirements.title}</b>
      {#if requirements.body.trim()}
        <div class="md">{@html renderMessage(requirements.body)}</div>
      {:else}
        <p class="missing">No additional requirement detail.</p>
      {/if}
    </div>
  {:else if expanded === 'docs' && evidence?.demonstrations.length}
    <div class="expand demonstrations" aria-label="Curated demonstrations">
      {#each evidence.demonstrations as demo (demo.id)}
        <span title={demo.document_slug}>{demo.label}</span>
        {#if demo.stale}
          <span class="chip warn" title="the document has changed since this was attached">stale</span>
        {/if}
      {/each}
      <small>Context documents attached by an older release; the node no longer keeps documents.</small>
    </div>
  {/if}

  {#if direct && !closed}
    <DirectPush {target} provider={review.provider} from={intent.lease} protection={protection ?? intent.protection} />
  {/if}

  <dl class="facts">
    <dt>{review.state === 'approved' ? 'Published' : 'Publishes'}</dt>
    <dd class="m">
      {#if landed}
        <a href={landed.url} target="_blank" rel="noreferrer">{landed.number !== null ? `${noun} ${landed.number}` : landed.url}</a>
      {:else if change}
        updates <a href={change.url} target="_blank" rel="noreferrer">{noun} {change.number}</a>
      {:else if initial}
        the repository's first commit, no {noun}
      {:else if direct}
        straight to {target?.base}, no {noun}
      {:else}
        new {noun}{intent.forge.draft ? ' (draft)' : ''}
      {/if}
      {#if initial}
        → {target?.project} · {target?.branch}
      {:else if direct}
        → {target?.project} · {target?.base} from {intent.lease?.slice(0, 8)}
      {:else if fork}
        → push to {fork}:{outputs.branch ?? target?.branch}, open {noun} on {target?.project}:{target?.base}
      {:else}
        → {target?.project} · {outputs.branch ?? target?.branch} into {target?.base}
      {/if}
      {#if intent.rewrite}
        <span
          class="chip warn"
          title="Force-push over the branch as submitted"
          >rewrites history · replaces <code>{intent.lease?.slice(0, 8)}</code></span
        >
      {/if}
      {#if drafting}
        <span class="drafting">
          {#if drafting.note}<span class="chip" class:warn={changeDraft?.draft}>{drafting.note}</span>{/if}
          <!-- On a peer's review, the owner marks it, with the operator's word. -->
          {#each drafting.actions as action (action.label)}
            <button class="lnk" disabled={busy} onclick={() => markReady(action.ready)}>{action.label}</button>
          {/each}
        </span>
      {/if}
    </dd>

  </dl>
  {#if remoteOwner && ownerDetail?.state === 'fetched'}
    <div class="banner dim">
      held by {nodeLabel(store.nodes, remoteOwner)} <b>· read from it just now</b>
      <Help label="About held by {nodeLabel(store.nodes, remoteOwner)}">It checks the branch for changes again when you decide.</Help>
    </div>
  {:else if remoteOwner}
    <div class="banner crit">
      held by {nodeLabel(store.nodes, remoteOwner)} <b>· decide there, or reload once it can be read</b>
      <Help label="About held by {nodeLabel(store.nodes, remoteOwner)}">{ownerDetail?.reason ?? 'Its checks and evidence stay on that node.'}</Help>
    </div>
  {/if}
  <!-- The reviewer's verdict first: it is what the decision is made on, and on a
       phone the shown work and evidence below it run to several screens. -->
  {#if verdict}
    <div class="verdict" class:rc={verdict.verdict === 'request_changes'}>
      <span class="vbar"></span>
      <div class="in">
        <div class="who"><b>{verdict.verdict === 'approve' ? 'Approves' : 'Request changes'}</b>{verdictRevision !== null ? ` · for revision ${verdictRevision}` : ''} · {verdict.model}{basisLabel(verdict.basis) ? ` · ${basisLabel(verdict.basis)}` : ''}{reviewer && verdictRevision === null ? ` · ${Math.round(reviewer.tokens_used / 1000)}k tokens` : ''}{verdictRevision === null && startedHow(reviewerView?.started_by) ? ` · ${startedHow(reviewerView?.started_by)}` : ''}</div>
        <div class="sum">{verdict.summary}</div>
        {#if verdict.findings?.length}
          <ul class="findings">
            {#each verdict.findings as f, i (i)}
              <li><span class="sev {f.severity ?? 'should'}">{f.severity ?? 'should'}</span><span class="path">{f.path ?? ''}{f.line ? `:${f.line}` : ''}</span><span class="fnote">{f.note}</span></li>
            {/each}
          </ul>
        {/if}
        {#if verdict.verdict === 'request_changes' && control?.kind === 'again' && !composing && !publishing}
          <div class="row"><button class="btn" disabled={busy} onclick={requestTheseChanges}>Request these changes…</button></div>
        {/if}
      </div>
    </div>
  {/if}

  <!-- Before the evidence, prose and files: it is what saves reading them again. -->
  {#if sinceReviewed}
    <section class="since">
      <div class="h4">
        Since your last verdict
        <b><code>{sinceReviewed.head_sha.slice(0, 8)}</code> → <code>{review.head_sha.slice(0, 8)}</code></b>
      </div>
      {#each sinceReviewed.responses as r, i (i)}
        <div class="response">
          <span class="said">{r.source === 'operator' ? 'You' : r.source === 'authority' ? 'A standing grant' : 'Not recorded who'} · {r.decision === 'revise' ? 'asked' : r.decision}{r.sent_edit ? ' · with an edit' : ''}</span>
          <q>{r.reason || '(no reason given)'}</q>
          <span class="answer">
            {#if !r.answered_by}
              not answered yet
            {:else if r.files === null}
              answered · the files it changed can no longer be read
            {:else if r.files.length === 0}
              answered with no change to the files
            {:else}
              answered in {#each r.files as f, fi (fi)}{fi ? ', ' : ''}<code>{f.path}</code>{/each}
            {/if}
          </span>
        </div>
      {/each}
      {#if sinceReviewed.unavailable}
        <p class="note dim">{sinceReviewed.unavailable}</p>
      {/if}
    </section>
  {/if}
  <!-- What the agent showed of the change working, before the evidence and
       files. Its title and body appear once, under On the forge. -->
  <ShownWork items={shownWork} onReview reviewer={review.review_session_id} node={remoteOwner ?? ''} />
  {#if !remoteOwner && !evidence}
    <div class="banner crit">
      verification evidence missing <b>· this review predates immutable candidate capture</b>
    </div>
  {/if}

  {#if review.state === 'revising'}
    <div class="banner ok">
      changes requested <b>· waiting on the agent to resubmit · {review.verdict_reason}</b>
    </div>
  {/if}
  {#if settled && !publishingNow}
    <div class="banner crit">
      {OUTCOME[settled.outcome]}
      <b>· {settled.note ?? `${settled.provider} ${settled.project} · ${settled.branch}`}</b>
    </div>
    {#if !popOpen}<PublicationSteps reviewId={id} live={liveProgress} loaded={settled} />{/if}
    <div class="recover">
      {#if settled.recoverable}
        <span class="note">{settled.remedy}</span>
        <button class="btn p" disabled={busy} onclick={retry}>Retry publication</button>
      {:else if settled.refusal}
        <span class="note">{settled.refusal}</span>
      {/if}
      {@render publishedAt()}
    </div>
  {:else if publishing && !publishingNow}
    <div class="banner crit">
      publication outcome requires reconciliation <b>· this review may have reached the forge; do not approve, revise, or reject it again</b>
    </div>
    {#if publication?.latest}
      <div class="recover">{@render publishedAt()}</div>
    {/if}
  {/if}

  {#snippet publishedAt()}
    {#if reconcileChange === null}
      <button class="btn" disabled={busy} onclick={() => (reconcileChange = '')}>Published at…</button>
    {:else}
      <input
        class="edit change"
        placeholder="the pull or merge request you opened: its address or number"
        aria-label="The change you opened by hand"
        bind:value={reconcileChange}
        disabled={busy}
      />
      <button class="btn p" disabled={busy || !reconcileChange.trim()} onclick={reconcile}>Record it</button>
      <button class="btn" disabled={busy} onclick={() => (reconcileChange = null)}>Cancel</button>
      <span class="note dim">The node checks it on the forge: the pushed commit, this branch into the base, open or merged.</span>
    {/if}
  {/snippet}

  <!-- Under generated details: your opener leads the description, the
       agent's text folds beneath it. `which` is the text it goes above. -->
  {#snippet generated(which: 'body' | 'description')}
    {@const locked = busy || publishing || surface.phone}
    <label class="opener">
      <span class="h5"
        >Opener {#if remoteOwner}<b>sent to {nodeLabel(store.nodes, remoteOwner)} with your approval</b>{:else if surface.phone}<b
            >written on the desktop</b
          >{/if}
        <Help label="About Opener">Yours, in your own words. It leads the description, with the agent's text folded beneath it.</Help></span
      >
      <textarea
        class="edit body grow"
        bind:value={opener}
        use:autogrow={opener}
        placeholder="What this is and why it matters"
        disabled={locked}
      ></textarea>
    </label>
    <details class="generated">
      <summary>{GENERATED_DETAILS} <b>the agent's text · collapsed on the forge</b></summary>
      {#if which === 'body'}
        <textarea class="edit body grow" bind:value={body} use:autogrow={body} disabled={locked}></textarea>
      {:else}
        <textarea class="edit body grow" bind:value={descBody} use:autogrow={descBody} disabled={locked}></textarea>
      {/if}
    </details>
  {/snippet}

  {#if authorship && authorship.misattributed.length > 0}
    <div class="banner">
      not authored as {authorship.identity.login}
      <b
        >· {authorship.misattributed.map((c) => `${c.sha.slice(0, 8)} by ${c.author_email}`).join(', ')} · ask the agent
        to re-author them; nothing is rewritten for you</b
      >
    </div>
  {/if}

  {#if !closed && stale.length > 0}
    <div class="banner crit">
      changed since submit <b>· {#each stale as p, i (p)}{i ? ', ' : ''}<code>{p}</code>{/each} · approve is disabled; ask the agent to resubmit</b>
    </div>
  {/if}

  <SectionHeader
    variant="pill"
    hint={closed ? 'as decided' : remoteOwner ? `as the agent asked · edited on ${nodeLabel(store.nodes, remoteOwner)}` : surface.phone ? 'edited on the desktop' : ''}
  >
    on the forge
    {#snippet aside()}<Help label="About On the forge">What approval sends with the commits: the text, the branch and the commits themselves. Edit the text in Source.</Help>{/snippet}
  </SectionHeader>
  {#if remoteOwner}
    <div class="note dim">Publishes as the agent wrote it. Edit on the node that holds it.</div>
  {:else}
  <div class="toggles forge-opts">
    <label class="toggle">
      <input type="checkbox" bind:checked={describe} disabled={busy || publishing || closed || surface.phone} />
      <span>{change ? `Replace the ${noun}'s title and description` : `Describe the ${noun} with its own title and description`}</span>
    </label>
    <label class="toggle">
      <input type="checkbox" bind:checked={commenting} disabled={busy || publishing || closed || surface.phone} />
      <span>Comment on the {noun}</span>
    </label>
  </div>
  {#if commenting}
    <textarea class="input edit body grow" aria-label="comment" bind:value={comment} use:autogrow={comment} disabled={busy || publishing || closed || surface.phone}></textarea>
  {/if}
  {#if change && !describe && !(commenting && comment.trim())}
    <div class="note dim">Approving only pushes; the {noun}'s text is left as it is.</div>
  {/if}
  {/if}
  {#if !closed && draftFromEarlier && forgeChanged.length}
    <!-- Your draft carried over a resubmission: say what it overrides. -->
    <div class="banner draft-earlier" role="status">
      <span>your edits are from {draftRevisionLabel} <b>· the agent changed {fieldList(forgeChanged)} since</b></span>
      <button class="btn" onclick={() => (forgeView = 'changes')}>Show changes</button>
      {#if !(busy || publishing || surface.phone || remoteOwner)}
        <button class="btn" onclick={clearEdits}>Clear edits</button>
      {/if}
    </div>
  {/if}
  {#if !closed}
    <!-- The one place the forge text is edited: Source, beside what it composes. -->
    <OutgoingPreview
      {id}
      {noun}
      bind:view={forgeView}
      remote={remoteOwner !== null}
      asked={{
        title,
        body,
        outputs: remoteOwner ? undefined : outputs,
        opener: opening ? opener : undefined,
        revision_id: revision?.id,
      }}
      local={{
        title,
        body,
        forge: remoteOwner ? intent.forge : outputs,
        change: change !== null,
        opensNone: initial || direct,
        generatedDetails,
        opener,
      }}
    >
      {#snippet actions()}
        {#if anyEdited}
          <span class="chip warn" title="approving publishes your version">edited</span>
          {#if !(busy || publishing || surface.phone || remoteOwner)}
            <button class="lnk" onclick={clearEdits}>Clear edits</button>
          {/if}
        {/if}
      {/snippet}
      {#snippet editor()}
        {@const locked = busy || publishing || surface.phone || remoteOwner !== null}
        {#if !summaryOnly}
          <input class="edit" aria-label="title" bind:value={title} disabled={locked} />
          {#if opening === 'body'}
            {@render generated('body')}
          {:else}
            <textarea class="edit body grow" aria-label="body" bind:value={body} use:autogrow={body} disabled={locked}></textarea>
          {/if}
        {:else if describe}
          <input class="edit" aria-label="description title" bind:value={descTitle} placeholder="title" disabled={locked} />
          {#if opening === 'description'}
            {@render generated('description')}
          {:else}
            <textarea class="edit body grow" aria-label="description" bind:value={descBody} use:autogrow={descBody} disabled={locked}></textarea>
          {/if}
        {:else}
          <div class="note dim">No title or description is sent{change ? `; tick “Replace the ${noun}'s title and description” to write one` : ''}.</div>
        {/if}
      {/snippet}
      {#snippet changes()}
        {#if !anyEdited}
          <div class="note dim">No edits</div>
        {:else}
          {#each forgeChanged as e (e.field)}
            <div class="edit-field">{e.field}</div>
            {#if e.turned}
              <div class="note dim">{e.turned === 'on' ? 'sent, where the agent asked for none' : 'not sent, where the agent asked for one'}</div>
            {:else}
              <WordDiff before={e.before} after={e.after} />
            {/if}
          {/each}
          {#each commitChanged as e (e.field)}
            <div class="edit-field">{e.field}</div>
            <WordDiff before={e.before} after={e.after} />
          {/each}
        {/if}
      {/snippet}
    </OutgoingPreview>
  {:else if !summaryOnly}
    <!-- Decided: the title and body as they went. -->
    <div class="summary">
      <b>{title || review.title}</b>
      <div class="md">{@html renderMessage(body)}</div>
    </div>
  {/if}

  {#if summary}
    <!-- The submitter's account for you, under the forge text: never sent. -->
    <ReviewSummaryRow reviewId={review.id} {summary} />
  {/if}

  {#if intent.commits?.length || squashing}
    <!-- Inside On the forge, below the text it sends: the branch and the
         commits are part of what goes (#1194). -->
    <div class="card on-s1 forge-commits">
      <div class="chead"><b>Commits</b>{#if review}<span class="scope ship-line">{shipLine(intent, ships, reworded)}</span>{/if}</div>
      {#if change === null && !initial && !direct && !remoteOwner}
        <label class="field branch">
          <span>Branch</span>
          <input class="input mono" bind:value={branchName} disabled={busy || publishing || closed || surface.phone} />
        </label>
      {/if}
      {#if review && droppedNote(ships)}
        <div class="note">
          {droppedNote(ships)}{squashing && intent.as_written !== undefined ? " The agent's own message would ship its commit as written." : ''}
        </div>
      {/if}
      {#if intent.commits?.length}
        <ul class="commits">
          {#each intent.commits as c (c.sha)}
            <li class:squashed={squashing}>
              <div class="line">
                <span class="subject" title={c.subject}><code>{c.sha.slice(0, 8)}</code> {c.subject}</span>
                {#if reworded[c.sha] !== undefined}<span class="chip warn">edited</span>{/if}
                {#if rewordable && commitMessages[c.sha] === undefined}
                  <button class="lnk" disabled={busy || publishing} onclick={() => editCommit(c)}>Edit message</button>
                {:else if rewordable}
                  <button class="lnk" disabled={busy || publishing} onclick={() => revertCommit(c.sha)}
                    >{reworded[c.sha] !== undefined ? 'Undo' : 'Close'}</button
                  >
                {/if}
              </div>
              {#if !squashing && commitMessages[c.sha] !== undefined}
                <CommitMessage
                  label={`message of ${c.sha.slice(0, 8)}`}
                  bind:value={commitMessages[c.sha]}
                  disabled={busy || publishing || !rewordable}
                />
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if squashing && !remoteOwner}
        <CommitMessage label="commit message" bind:value={message} disabled={busy || publishing || closed || surface.phone} />
      {/if}
    </div>
  {/if}

  <!-- The diff is the file list: every file folds under a header with its
       counts, and one changed since submit says so there. Editing keeps the
       same frame, with an editor as an editable file's body. -->
  <SectionHeader
    variant="pill"
    class="files-head"
    detail={files.length}
    hint={editing
      ? editedFiles === 0
        ? 'no edits yet'
        : `${editedFiles} file${editedFiles === 1 ? '' : 's'} edited · sent with Request changes`
      : ''}
  >
    files
    {#snippet aside()}
      <Help label="About files">Viewed marks are your own progress, never approval.</Help>
      {#if !closed && !remoteOwner && !surface.phone}
        {#if !editing}
          <button class="lnk" disabled={busy || publishing} onclick={startEditing}>Edit the diff</button>
          <Help label="About Edit the diff">Edits go back as a request for changes; the agent applies them.</Help>
        {:else}
          <button class="lnk" disabled={busy || publishing} onclick={discardEdits}>Discard edits</button>
        {/if}
      {/if}
    {/snippet}
  </SectionHeader>
  {#if editing}
    {#if loadingFiles}
      <div class="empty">Opening the files…</div>
    {:else if fileError}
      <div class="banner crit">could not open the files <b>· {fileError}</b></div>
    {:else}
      {#if editable.size === 0}
        <div class="banner dim">
          nothing here can be edited <b>· each file below says why</b>
        </div>
      {/if}
      <DiffFiles items={editItems} startOpen={() => [...editable].filter(([, f]) => f.now !== f.head).map(([p]) => p)}>
        {#snippet chips(path)}
          {@const f = editable.get(path)}
          {@const r = readOnly.find((x) => x.path === path)}
          {#if f && f.now !== f.head}<span class="chip warn">edited</span>{/if}
          {#if r}<span class="chip" class:warn={stale.includes(path)}>read-only · {r.why}</span>{/if}
        {/snippet}
        {#snippet body(path)}
          {@const f = editable.get(path)}
          {#if f}
            {#if DiffEditor}<DiffEditor {path} original={f.original} head={f.head} onchange={onFileChange} />{/if}
          {:else}
            {@const block = diffFiles.find((d) => d.path === path)}
            {#if block}<Diff diff={block.lines.join('\n')} />{/if}
          {/if}
        {/snippet}
      </DiffFiles>
    {/if}
  {:else}
    {#if sinceReviewed?.diff}
      <div class="tabs" role="tablist">
        <button role="tab" class:on={diffView === 'since'} aria-selected={diffView === 'since'} onclick={() => (diffView = 'since')}>
          Since last verdict · {sinceReviewed.files?.length ?? 0} files
        </button>
        <button role="tab" class:on={diffView === 'full'} aria-selected={diffView === 'full'} onclick={() => (diffView = 'full')}>
          Full change · {files.length} files
        </button>
      </div>
    {/if}
    {#if diffView === 'since' && sinceReviewed?.diff}
      <ReviewDiff
        diff={sinceReviewed.diff}
        collapsed
        {stale}
        context={pinnedContext(sinceReviewed.revision_id)}
        {viewed}
      />
    {:else}
      <ReviewDiff
        diff={review.diff}
        collapsed
        {stale}
        context={pinnedContext()}
        {viewed}
        onpick={threadsBlocked ? undefined : pickLine}
        marks={threadMarks}
      />
    {/if}
  {/if}

  {#if review}
    <ReviewThreads
      reviewId={id}
      revisionId={revision?.id}
      {revisionNumber}
      paths={diffFiles.map((f) => f.path)}
      {threads}
      bind:anchor={threadAnchor}
      bind:composing={threadComposing}
      blocked={threadsBlocked}
      onthreads={(next) => (threads = next)}
    />
  {/if}

  {#if closed}
    <!-- decided: there is nothing left to edit -->
  {:else if remoteOwner}
    <p class="note">Editing the diff needs the worktree, which is on {nodeLabel(store.nodes, remoteOwner)}.</p>
  {:else if surface.phone}
    <p class="note">Edit diffs on a desktop.</p>
  {/if}

  {#if readiness?.ready && readiness.note && !closed}
    <div class="note dim">{readiness.note}</div>
  {/if}

  {#if closed}
    <div class="decided" class:approved={review.state === 'approved'}>
      {#if review.state === 'approved'}
        {#if landed}
          Approved and published as
          <a href={landed.url} target="_blank" rel="noreferrer">{landed.number !== null ? `${noun} ${landed.number}` : landed.url}</a>
        {:else}
          Approved
        {/if}
      {:else if review.state === 'gone'}
        Closed <b>· no longer open on the node that held it</b>
      {:else}
        {CLOSED_LABEL[review.state] ?? review.state}{#if review.verdict_reason}<b>{` · ${review.verdict_reason}`}</b>{/if}
      {/if}
    </div>
    {#if session?.work_item_id}
      <CloseTask itemId={session.work_item_id} merging={review.state === 'approved'} />
    {/if}
  {:else}
  <!-- Everything that answers a verdict sits in the bar, so it is in view
       wherever on the page the verdict was given. -->
  <div class="decide" role="group" aria-label="Verdict" use:dock>
    {#if error}
      <div class="banner crit">refused <b>· {error}</b></div>
    {/if}
    {#if draftState === 'conflict'}
      <div class="banner crit draft-conflict">
        <span>changed on another device <b>· {draftTheirs?.reason ? `it says “${draftTheirs.reason}”` : 'its draft differs from this one'}</b></span>
        <button class="btn" onclick={takeTheirs}>Use theirs</button>
        <button class="btn" onclick={keepMine}>Keep mine</button>
      </div>
    {/if}
    {#if draftMessage !== null}
      <div class="banner crit draft-conflict">
        <span>commit message drafted against an earlier revision <b>· it says “{draftMessage.split('\n')[0]}”; this revision's is in the box</b></span>
        <button class="btn" onclick={() => settleDraftMessage(true)}>Use the draft's</button>
        <button class="btn" onclick={() => settleDraftMessage(false)}>Keep this revision's</button>
      </div>
    {/if}
    {#if review && !ships.own && ships.dropped.length}
      <div class="banner">
        signature dropped <b>· approving ships a new, unsigned commit in place of the agent's signed {ships.dropped
            .map((sha) => sha.slice(0, 8))
            .join(', ')}</b>
        {#if squashing && intent.as_written !== undefined}<i>The agent's own message ships its commit as written, signature kept.</i>{/if}
      </div>
    {/if}
    {#if aiFindings?.length}
      <div class="card on-s1 picks">
        <div class="chead"><b>From the AI review</b><span class="scope">untick a finding to leave it out</span></div>
        <div class="toggles">
          {#each aiFindings as f, i (i)}
            <label class="toggle">
              <input type="checkbox" checked={f.on} disabled={busy} onchange={(e) => tickFinding(i, e.currentTarget.checked)} />
              <span><span class="sev {f.finding.severity ?? 'should'}">{f.finding.severity ?? 'should'}</span><span class="path">{f.finding.path ?? ''}{f.finding.line ? `:${f.finding.line}` : ''}</span><span class="fnote">{f.finding.note}</span></span>
            </label>
          {/each}
        </div>
      </div>
    {/if}
    <!-- The reason box is the composer: Request changes and Reject send what
         it holds, in one click each. -->
    <div class="row verdicts">
      <span class="approve">
        {#if popOpen}
          <!-- While approving, only this attempt's steps: the record loaded
               before it is an earlier attempt's. -->
          <PublicationPopover
            reviewId={id}
            live={liveProgress}
            loaded={approving ? null : (publication?.latest ?? null)}
            count={popCount}
            ended={popEnded}
            {busy}
            onhide={hidePop}
            onretry={retry}
          />
        {/if}
        {#if publishingNow && popHidden}
          <button class="btn p" onclick={() => (popHidden = false)}>Publishing{popCount ? ` ${popCount}` : '…'}</button>
        {:else}
          <button class="btn p" disabled={approveBlocked !== null} onclick={() => decide('approve')}>
            Approve and publish
          </button>
        {/if}
      </span>
      <textarea
        class="input reason"
        rows="1"
        bind:this={reasonInput}
        bind:value={reason}
        use:autogrow={reason}
        disabled={busy || publishing}
        aria-label="Reason"
        placeholder={composerLabel(composing ?? 'revise', editedFiles).replace(' The agent reads this.', '') + ' · goes back to the agent'}
        onfocus={() => (composing ??= 'revise')}
      ></textarea>
      <button class="btn" disabled={reviseBlocked !== null} title={reviseBlocked ?? undefined} onclick={() => decide('revise')}>
        {editedFiles > 0 ? 'Send edits and request changes' : 'Request changes'}
      </button>
      <button class="btn d" disabled={rejectBlocked !== null} title={rejectBlocked ?? undefined} onclick={() => decide('reject')}>Reject</button>
    </div>
    {#if (approveBlocked && !publishingNow) || (reason.trim() === '' && composing)}
      <p class="why">
        {#if approveBlocked}
          Approve: {approveBlocked}.
          {#if waitsOn && approveBlocked === waitsOn && !forgeChecking}
            <button class="lnk" onclick={() => (approveAnyway = true)}>Approve anyway</button>
          {/if}
          {#if readiness && !readiness.ready && !busy && !publishing && stale.length === 0}
            <a class="lnk" href={readiness.settings}>Bind a token in Settings</a>
          {/if}
        {/if}
        {#if reviseBlocked && composing}{approveBlocked ? ' ' : ''}Request changes: {reviseBlocked}.{/if}
      </p>
    {/if}
    <div class="draft-state" aria-live="polite">{draftLine}</div>
  </div>
  {/if}
  <CheckDetail run={openRun} onclose={() => (openRun = null)} />
{/if}

<style>
  .recover {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    margin: 6px 0 12px;
  }
  .recover .change {
    flex: 1 1 260px;
    min-width: 0;
  }
  .head {
    display: grid;
    grid-template-columns: 3px 72px minmax(0, 1fr) auto;
    gap: 0 14px;
    align-items: center;
    background: linear-gradient(90deg, var(--wash-wait), var(--s1) 42%);
    border-radius: 4px;
    padding: 10px 14px 10px 0;
    overflow: hidden;
  }
  .head .bar {
    align-self: stretch;
    background: var(--wait);
    border-radius: 2px 0 0 2px;
  }
  .head.stale {
    background: linear-gradient(90deg, var(--wash-crit), var(--s1) 42%);
  }
  .head.stale .bar {
    background: var(--crit);
  }
  .head.approved {
    background: linear-gradient(90deg, var(--wash-ok), var(--s1) 42%);
  }
  .head.approved .bar {
    background: var(--ok);
  }
  .head.closed {
    background: linear-gradient(90deg, var(--wash-dim), var(--s1) 42%);
  }
  .head.closed .bar {
    background: var(--dim);
  }
  .t {
    font-weight: 500;
    min-width: 0;
  }
  .t em {
    font-style: normal;
    font-weight: 400;
    color: var(--wait);
  }
  .head.stale .t em {
    color: var(--crit);
  }
  .head.approved .t em {
    color: var(--ok);
  }
  .head.closed .t em {
    color: var(--dim);
  }
  /* The agent is revising: nothing waits on you. */
  .head.revising {
    background: linear-gradient(90deg, var(--wash-run), var(--s1) 42%);
  }
  .head.revising .bar {
    background: var(--acc);
  }
  .head.revising .t em {
    color: var(--acc);
  }
  /* The published change, where the review now lives on. */
  .head .pr {
    font: 12.5px var(--mono);
    white-space: nowrap;
    color: var(--acc);
  }
  .t small {
    display: block;
    font: 12px var(--mono);
    color: var(--dim);
    margin-top: 2px;
  }
  .facts {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 5px 16px;
    font-size: 13.5px;
    margin: 0;
  }
  .facts dt {
    font: 500 12px var(--sans);
    color: var(--dim);
    padding-top: 3px;
  }
  .facts dd {
    margin: 0;
  }
  .facts dd.m {
    font: 12.5px var(--mono);
    color: var(--ink2);
  }
  /* The status line: items in a row, a dot between each. */
  /* Who checked this: one chip per item, each with its glyph; the ones
     that open a detail beneath are buttons with a chevron. */
  .status {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    margin: 6px 0 2px;
    font: 12px var(--mono);
    color: var(--ink2);
  }
  .status .chip {
    font-size: 11.5px;
    padding: 2px 7px;
    gap: 5px;
  }
  .status .chip .i {
    color: var(--dim);
  }
  .status .chip .i.ok,
  .status .chip.ok {
    color: var(--ok);
  }
  .status .chip .i.crit,
  .status .chip.crit {
    color: var(--crit);
  }
  .status .chip .i.run {
    color: var(--acc);
  }
  .status .chip.ok .i,
  .status .chip.crit .i {
    color: inherit;
  }
  .status button.chip {
    border: 0;
    cursor: pointer;
    font-family: var(--mono);
  }
  .status .chev {
    color: var(--dim);
    font-size: 10px;
    background: none;
    border: 0;
    padding: 0;
    cursor: pointer;
  }
  .status .dim {
    color: var(--dim);
  }
  .status .lnk {
    font: inherit;
  }
  .status .btn {
    padding: 2px 9px;
    font-size: 12px;
  }
  .expand {
    margin: 4px 0 6px;
    padding: 10px;
    border-radius: 4px;
    background: var(--s1);
    font-size: 12.5px;
  }
  .expand p {
    margin: 5px 0;
    white-space: pre-wrap;
  }
  .expand .md {
    margin: 5px 0;
    overflow-wrap: anywhere;
  }
  /* Wrapped: a failure line cut off at the panel's edge says nothing. */
  .expand pre.failures {
    max-height: 210px;
    margin: 2px 0 4px 16px;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    padding-left: 8px;
    border-left: 2px solid var(--crit);
    font: 11px/1.45 var(--mono);
    color: var(--ink2);
  }
  .runs-said {
    font: 11.5px var(--mono);
    color: var(--ok);
  }
  .runs-said.bad {
    color: var(--crit);
  }
  .runs {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .runs li {
    border-top: 1px solid var(--rule);
  }
  .runs li:first-child {
    border-top: 0;
  }
  .run {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  /* One line per check: the whole of it opens the run's detail. */
  .run .line {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 0;
    background: none;
    border: 0;
    color: inherit;
    text-align: left;
    cursor: pointer;
  }
  .run .line:hover code {
    color: var(--ink);
  }
  .run code {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font: 11.5px var(--mono);
    color: var(--ink2);
  }
  .run .dur {
    font: 11px var(--mono);
    color: var(--dim);
    white-space: nowrap;
  }
  .run .fold {
    font-size: 11px;
    color: var(--dim);
  }
  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--wait);
  }
  .dot.ok {
    background: var(--ok);
  }
  .dot.bad {
    background: var(--crit);
  }
  .missing,
  .demonstrations small {
    color: var(--dim);
  }
  .demonstrations {
    display: flex;
    align-items: baseline;
    gap: 8px;
    flex-wrap: wrap;
    font-size: 12.5px;
  }
  .demonstrations > span:not(.chip) {
    font: 12px var(--mono);
  }
  .checks {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .chip.ok {
    background: var(--wash-ok);
    color: var(--ok);
  }
  .checks .chip.bad {
    background: var(--wash-crit);
    color: var(--crit);
  }
  .verdict {
    display: grid;
    grid-template-columns: 3px minmax(0, 1fr);
    gap: 0 14px;
    background: var(--s1);
    border-radius: 4px;
    overflow: hidden;
  }
  .vbar {
    background: var(--acc);
  }
  .verdict.rc .vbar {
    background: var(--wait);
  }
  .verdict .in {
    padding: 10px 14px 12px 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .who {
    font: 12px var(--mono);
    color: var(--dim);
  }
  .who b {
    font-weight: 500;
    color: var(--acc);
  }
  .verdict.rc .who b {
    color: var(--wait);
  }
  .sum {
    font-size: 13.5px;
    max-width: 70ch;
  }
  .findings {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin: 2px 0 0;
    padding: 0;
    list-style: none;
  }
  .findings li {
    display: grid;
    grid-template-columns: 64px 170px minmax(0, 1fr);
    gap: 10px;
    font-size: 12.5px;
  }
  .sev {
    font: 11px var(--mono);
    color: var(--wait);
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }
  .sev.nit {
    color: var(--dim);
  }
  .sev.blocking {
    color: var(--crit);
  }
  .path {
    font: 12px var(--mono);
    color: var(--ink2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  @media (max-width: 700px) {
    .evidence-grid {
      grid-template-columns: 1fr;
    }
    .findings li {
      grid-template-columns: 64px 1fr;
    }
    .path {
      grid-column: 2;
    }
    /* Under its severity and path, not squeezed into the severity's column. */
    .fnote {
      grid-column: 1 / -1;
    }
  }
  .edit {
    background: var(--s1);
    border: 0;
    border-radius: 4px;
    color: var(--ink);
    padding: 9px 11px;
    font: 13.5px var(--sans);
  }
  .edit.body {
    font-family: var(--sans);
  }
  .note {
    font-size: 12.5px;
    color: var(--wait);
  }
  .note.dim {
    color: var(--dim);
  }
  .summary {
    background: var(--s1);
    border-radius: 4px;
    padding: 9px 11px;
    font-size: 13.5px;
  }
  .summary .md {
    margin: 5px 0 0;
    color: var(--ink2);
    overflow-wrap: anywhere;
  }
  /* Rendered Markdown: the summary and the pinned requirements. */
  .md > :global(:first-child) {
    margin-top: 0;
  }
  .md > :global(:last-child) {
    margin-bottom: 0;
  }
  .md :global(p),
  .md :global(ul),
  .md :global(ol),
  .md :global(pre),
  .md :global(blockquote) {
    margin: 4px 0;
  }
  .md :global(ul),
  .md :global(ol) {
    padding-left: 2.5ch;
  }
  .md :global(h1),
  .md :global(h2),
  .md :global(h3),
  .md :global(h4) {
    margin: 0.7em 0 0.2em;
    font-size: 1em;
    font-weight: 600;
    color: var(--ink);
  }
  .md :global(code) {
    font: 0.9em var(--mono);
    background: var(--s2);
    border-radius: 3px;
    padding: 0 3px;
  }
  .md :global(pre) {
    background: var(--s2);
    border-radius: 4px;
    padding: 8px 10px;
    overflow-x: auto;
  }
  .md :global(pre code) {
    background: none;
    padding: 0;
    overflow-wrap: normal;
  }
  .md :global(blockquote) {
    border-left: 2px solid var(--rule);
    padding-left: 1.5ch;
  }
  .md :global(a) {
    color: var(--acc);
  }
  .md :global(.no-fetch) {
    color: var(--dim);
  }
  .opener {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .opener .h5,
  .generated summary {
    font-size: 12.5px;
    color: var(--ink);
  }
  .opener .h5 b,
  .generated summary b {
    font-weight: 400;
    color: var(--dim);
  }
  .generated {
    margin: 4px 0;
  }
  .generated summary {
    cursor: pointer;
    padding: 2px 0;
  }
  .facts .drafting {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    margin-left: 6px;
  }
  .facts .chip.warn {
    background: var(--wash-wait);
    color: var(--wait);
    margin-left: 6px;
  }
  .commits {
    list-style: none;
    margin: 0 0 8px;
    padding: 0;
    font: 12.5px var(--mono);
  }
  .commits li {
    padding: 3px 0;
  }
  .commits .line {
    display: flex;
    align-items: baseline;
    gap: 8px;
  }
  .commits .subject {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .commits .chip.warn {
    background: var(--wash-wait);
    color: var(--wait);
  }
  .commits li.squashed {
    color: var(--dim);
  }
  .commits code {
    color: var(--dim);
    margin-right: 6px;
  }
  .forge-commits {
    margin-top: 10px;
    grid-template-columns: minmax(0, 1fr);
  }
  .branch {
    max-width: 420px;
  }
  .draft-state {
    font: 12px var(--mono);
    color: var(--dim);
  }
  /* Kept in the page for the live region; takes no room while it says nothing. */
  .draft-state:empty {
    margin-top: -8px;
  }
  .draft-earlier {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    margin: 6px 0;
  }
  .edit-field {
    font: 11.5px var(--mono);
    color: var(--dim);
    margin-top: 4px;
  }
  .draft-conflict {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .since {
    margin: 12px 0;
  }
  .since .response {
    display: grid;
    gap: 2px;
    padding: 6px 0;
    border-top: 1px solid var(--rule);
    font-size: 13px;
  }
  .since .said,
  .since .answer {
    color: var(--dim);
    font: 12.5px var(--sans);
  }
  .since q {
    quotes: none;
  }
  .tabs {
    display: flex;
    gap: 6px;
    margin: 10px 0 6px;
  }
  .tabs button {
    font: 12.5px var(--sans);
    padding: 4px 10px;
    border: 1px solid var(--rule);
    border-radius: 4px;
    background: var(--s1);
    color: var(--dim);
  }
  .tabs button.on {
    color: inherit;
    border-color: currentColor;
  }
  /* However long the review, the verdict stays on screen. On a phone it docks
     the navigation mark above it (use:dock). */
  .decide {
    position: sticky;
    bottom: 0;
    z-index: 5;
    display: grid;
    gap: 8px;
    background: var(--bg);
    border-top: 1px solid var(--rule);
    padding: 12px 0 calc(12px + env(safe-area-inset-bottom));
  }
  /* The publish pop-over is placed against the Approve button. */
  .decide .approve {
    position: relative;
    display: inline-flex;
  }
  .decide .row {
    display: flex;
    gap: 10px;
    flex-wrap: wrap;
    align-items: center;
  }
  .decide .reason {
    flex: 1 1 220px;
    min-width: 0;
    min-height: 32px;
    resize: none;
  }
  .picks .toggle .sev {
    margin-right: 8px;
  }
  .picks .toggle .path {
    font: 12px var(--mono);
    color: var(--dim);
    margin-right: 8px;
  }
  .decide .why {
    margin: 0;
    font-size: 12px;
    color: var(--dim);
  }
  .decided {
    border-left: 3px solid var(--dim);
    border-radius: 4px;
    background: linear-gradient(90deg, var(--wash-dim), var(--s1) 50%);
    padding: 10px 12px;
    font: 13px var(--sans);
    color: var(--ink2);
    overflow-wrap: anywhere;
  }
  .decided b {
    font-weight: 400;
    color: var(--ink);
  }
  .decided.approved {
    border-left-color: var(--ok);
    background: linear-gradient(90deg, var(--wash-ok), var(--s1) 50%);
    color: var(--ok);
  }
  @media (max-width: 700px) {
    .decide {
      padding-bottom: 12px;
    }
    /* Three verdicts in one row: two rows of buttons would take a quarter of
       the screen above the tabs. */
    .decide .row.verdicts {
      display: grid;
      grid-template-columns: repeat(3, minmax(0, 1fr));
      gap: 8px;
    }
    .decide .reason {
      grid-column: 1 / -1;
      grid-row: 1;
    }
    .decide .row.verdicts .btn {
      padding: 6px 8px;
      line-height: 1.25;
    }
  }
</style>
