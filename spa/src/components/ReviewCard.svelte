<script lang="ts">
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { HELD_TITLE, nodeLabel, unreachableReason } from '../lib/nodes'
  import { isNarrativeReport } from '../lib/reports'
  import { store } from '../lib/store.svelte'
  import { publicationFailure, reviewChecks, reviewVerdict, type Review } from '../lib/types'
  import { checksState } from '../lib/verdicts'
  import { directMarker, parseTarget } from '../lib/direct'
  import { afterLine } from '../lib/reviewDependencies'
  let { review }: { review: Review } = $props()

  const noun = $derived(review.provider === 'gitlab' ? 'MR' : 'PR')
  const held = $derived(unreachableReason(store.nodes, store.mesh, review.node_id))
  const verdict = $derived(reviewVerdict(review))
  const checks = $derived(checksState(reviewChecks(review)))
  const files = $derived.by(() => {
    try {
      return (JSON.parse(review.files) as unknown[]).length
    } catch {
      return 0
    }
  })
  const narrative = $derived(isNarrativeReport(review))
  /** Pushes straight to its base, while the operator is warned of that. */
  const direct = $derived(narrative ? null : directMarker(parseTarget(review.target)))
  const failed = $derived(publicationFailure(review))
  /** What it publishes after, by name. */
  const after = $derived(narrative ? null : afterLine(review.after))
  const label = $derived.by(() => {
    if (isNarrativeReport(review)) {
      const state = review.state
      return state === 'acknowledged' ? 'Acknowledged report' : state === 'revising' ? 'Report changes requested' : 'Narrative report'
    }
    if (failed !== null) return 'Publication failed'
    return review.state === 'revising' ? 'Changes requested' : review.state === 'publishing' ? 'Publishing — reconcile' : 'Review'
  })
  // Waiting on you is amber; waiting on the agent the accent; refused red; a
  // review its owner holds while out of reach is quiet.
  const tone = $derived(held !== null ? 'dim' : failed !== null ? 'crit' : review.state === 'revising' ? 'run' : 'wait')
</script>

<a class="qrow gutter tone-{tone}" href="/reviews/{review.id}">
  <span class="age">{formatAge(review.created_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{narrative ? ICON.report_message : ICON.pull_request}</span>
  <span class="body">
    <span class="ti"
      ><em>{label}</em>{review.title}{#if review.lane}<span class="lane" title="Submitted by your own agent {review.lane}"
          ><span aria-hidden="true">{ICON.subagent}</span> {review.lane}</span
        >{/if}</span
    >
    <span class="qrow-meta">
      {#if narrative}
        <span>Narrative report · no code publication</span>
        <span><span class="i">{ICON.runner}</span><code>{nodeLabel(store.nodes, review.node_id)}</code></span>
        <span><span class="i">{ICON.node_tool}</span><code>{review.channel}</code></span>
        {#if review.claimed_ms}<span>claimed</span>{/if}
      {:else}
        <span class="chip solid" title="{files} file{files === 1 ? '' : 's'}"><span aria-hidden="true">{ICON.read}</span> {files}</span>
        <span class="chip solid"><span class="ok">+{review.added}</span><span class="crit">−{review.removed}</span></span>
        {#if checks}
          <span class="chip solid" class:run={checks === 'running'}
            ><span class={checks === 'passed' ? 'ok' : checks === 'running' ? '' : 'crit'} aria-hidden="true"
              >{checks === 'passed' ? ICON.passed : checks === 'running' ? ICON.ring_or_spinner : ICON.failed}</span
            >
            {checks === 'running' ? 'checks running' : checks === 'passed' ? 'checks' : 'checks failed'}</span
          >
        {/if}
        <span><span class="i">{ICON.runner}</span><code>{nodeLabel(store.nodes, review.node_id)}</code></span>
        <span><span class="i">{ICON.node_tool}</span><code>{review.channel}</code></span>
        <span>{direct ? 'no ' + noun : noun}</span>
        {#if direct}<span class="warn">{direct}</span>{/if}
        {#if review.claimed_ms}<span>claimed</span>{/if}
        {#if verdict}
          <span class:ok={verdict.verdict === 'approve'} class:warn={verdict.verdict === 'request_changes'}
            >{verdict.verdict === 'approve' ? 'reviewer approves' : 'reviewer suggests changes'}</span
          >
        {:else if review.review_session_id}
          <span>reviewing</span>
        {/if}
        {#if after}<span>{after}</span>{/if}
        {#if failed}<span class="why">{failed}</span>{/if}
      {/if}
    </span>
  </span>
  <span class="side"
    ><span class="act" class:quiet={held !== null} title={held !== null ? HELD_TITLE : undefined}
      >{held !== null ? held : narrative ? 'Open report' : review.state === 'publishing' ? 'Reconcile' : 'Open'}</span
    ></span
  >
</a>

<style>
  .body,
  .ti {
    display: block;
    min-width: 0;
  }
  .lane {
    font: 10.5px var(--mono);
    letter-spacing: 0.04em;
    color: var(--acc);
    background: var(--wash-run);
    padding: 1px 6px;
    border-radius: 4px;
    margin-left: 8px;
    vertical-align: 1px;
  }
  .act {
    font: 600 13px var(--sans);
    color: var(--acc);
    padding: 0 6px;
  }
  .act.quiet {
    font: 12px var(--sans);
    color: var(--ink2);
    white-space: normal;
    text-align: right;
  }
  .ok {
    color: var(--ok);
  }
  .warn {
    color: var(--wait);
  }
  .why {
    color: var(--crit);
  }
</style>
