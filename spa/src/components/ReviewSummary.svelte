<script lang="ts">
  // The submitter's summary for the operator (`submit_review`'s `note`): one
  // row under the forge text, its first lines dimmed, opening to the rest as
  // rendered Markdown. It never goes to the forge. Closed by default; opening
  // it is remembered on this device, per review.
  import { Help } from '@tracon/ui/svelte'

  import { previewLine, renderWithoutFetching } from '../lib/markdown'
  import type { ReviewSummary } from '../lib/types'

  let { reviewId, summary }: { reviewId: string; summary: ReviewSummary } = $props()

  const key = $derived(`tracon-summary-open-${reviewId}`)
  let open = $state(false)
  $effect(() => {
    try {
      open = localStorage.getItem(key) === '1'
    } catch {
      open = false
    }
  })

  function toggle(event: Event) {
    open = (event.currentTarget as HTMLDetailsElement).open
    try {
      if (open) localStorage.setItem(key, '1')
      else localStorage.removeItem(key)
    } catch {
      // Not remembered; it still opens.
    }
  }

  /** The first three lines for the closed row, their Markdown folded to one line each. */
  const preview = $derived(
    summary.markdown
      .split('\n')
      .map((line) => line.trim())
      // A code fence's own line says nothing; the code inside it still shows.
      .filter((line) => line && !line.startsWith('```') && !line.startsWith('~~~'))
      .slice(0, 3)
      .map(previewLine),
  )
</script>

<details class="card on-s1 summary-row" {open} ontoggle={toggle} data-testid="review-summary">
  <summary class="chead">
    <b>Summary</b>
    <Help label="About Summary">The agent's account for you: what it verified and how, what it did not, and what to look at first. It is not sent to the forge.</Help>
    <span class="acts">
      <span class="at" title={summary.head_sha}>at <code>{summary.head_sha.slice(0, 8)}</code></span>
      {#if summary.stale}<span class="chip warn" title={summary.stale_reason ?? undefined}>stale</span>{/if}
    </span>
    {#if !open}
      <!-- Inside the summary element so it shows while closed and opens the row when clicked. -->
      <span class="lead">{#each preview as line, i (i)}<span class="line">{@html line}</span>{/each}</span>
    {/if}
  </summary>
  <div class="md">{@html renderWithoutFetching(summary.markdown)}</div>
</details>

<style>
  .summary-row:not([open]) .md {
    display: none;
  }
  .summary-row > summary {
    min-width: 0;
  }
  .summary-row .acts {
    flex-wrap: wrap;
  }
  .lead {
    flex-basis: 100%;
    /* A flex item is as wide as its longest unbroken line unless told otherwise. */
    min-width: 0;
    display: flex;
    flex-direction: column;
    padding-left: 12px;
    color: var(--dim);
    font-size: 13px;
    line-height: 1.45;
  }
  .lead .line {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .at {
    white-space: nowrap;
    color: var(--dim);
    font-size: 12px;
  }
  .md {
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: 13.5px;
    line-height: 1.5;
  }
</style>
