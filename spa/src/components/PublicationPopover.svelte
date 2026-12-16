<script lang="ts">
  // The steps of a publication this page started, in a pop-over on the
  // Approve button: the eye is already there. Hiding it leaves the
  // publication running; the button then says how far it has got and brings
  // it back. An attempt that ends without publishing stays open on the step
  // that stopped, with Retry when the node can retry it.
  import PublicationSteps from './PublicationSteps.svelte'
  import type { PublicationProgress, PublicationView } from '../lib/types'

  interface Props {
    reviewId: string
    live: PublicationProgress | null
    loaded: PublicationView | null
    /** `3 of 6`, or null before the node has planned the steps. */
    count: string | null
    /** The attempt ended without publishing: the record it left. */
    ended: PublicationView | null
    busy: boolean
    onhide: () => void
    onretry: () => void
  }

  let { reviewId, live, loaded, count, ended, busy, onhide, onretry }: Props = $props()

  const HEAD = { failed: 'Publication failed', uncertain: 'Publication outcome unknown', not_attempted: 'Not published' } as const
  const head = $derived(ended ? (HEAD[ended.outcome as keyof typeof HEAD] ?? 'Not published') : 'Publishing')
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onhide()} />

<div class="pub-pop" class:ended role="dialog" aria-label={head}>
  <header>
    <span class="h">{head}</span>
    {#if count && !ended}<span class="count">{count}</span>{/if}
    <button class="x" type="button" title={ended ? 'Close' : 'Hide; it carries on'} aria-label={ended ? 'Close' : 'Hide'} onclick={onhide}>×</button>
  </header>
  <PublicationSteps {reviewId} {live} {loaded} />
  {#if ended}
    {#if ended.recoverable}
      <div class="act">
        <span class="note">{ended.remedy}</span>
        <button class="btn p" type="button" disabled={busy} onclick={onretry}>Retry publication</button>
      </div>
    {:else if ended.refusal}
      <p class="note">{ended.refusal}</p>
    {/if}
  {:else}
    <p class="foot">Carries on if you leave the page.</p>
  {/if}
</div>

<style>
  .pub-pop {
    position: absolute;
    z-index: 5;
    bottom: calc(100% + 10px);
    left: 0;
    width: min(320px, calc(100vw - 24px));
    background: var(--s2);
    border-radius: 8px;
    padding: 12px 14px;
    box-shadow:
      0 10px 30px rgb(0 0 0 / 0.45),
      inset 0 0 0 1px var(--rule);
    display: grid;
    gap: 6px;
    text-align: left;
  }
  /* The arrow points at the Approve button below. */
  .pub-pop::after {
    content: '';
    position: absolute;
    bottom: -6px;
    left: 40px;
    width: 12px;
    height: 12px;
    background: var(--s2);
    transform: rotate(45deg);
    box-shadow: 1px 1px 0 var(--rule);
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 8px;
  }
  .h {
    font: 600 13px var(--sans);
    color: var(--ink);
  }
  .ended .h {
    color: var(--crit);
  }
  .count {
    font: 12px var(--sans);
    font-variant-numeric: tabular-nums;
    color: var(--ink2);
  }
  .x {
    margin-left: auto;
    background: none;
    border: 0;
    color: var(--dim);
    font-size: 16px;
    line-height: 1;
    cursor: pointer;
    padding: 2px 4px;
  }
  .x:hover {
    color: var(--ink);
  }
  .pub-pop :global(.pub-steps) {
    margin: 0;
  }
  .foot,
  .note {
    margin: 0;
    font-size: 12px;
    color: var(--dim);
  }
  .act {
    display: grid;
    gap: 8px;
    justify-items: start;
  }
</style>
