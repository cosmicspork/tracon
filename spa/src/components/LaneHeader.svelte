<script lang="ts">
  // A lane's header on Home, as the transcript heads a turn: a mono pill,
  // the count, a dashed rule, then a hint or actions on the right.
  import type { Snippet } from 'svelte'

  let {
    heading,
    count,
    hint = '',
    aside,
  }: { heading: string; count: number; hint?: string; aside?: Snippet } = $props()
</script>

<div class="sec">
  <h2 class="pill">{heading}</h2>
  <span class="n">{count}</span>
  <span class="rule" aria-hidden="true"></span>
  {#if hint}<span class="hint">{hint}</span>{/if}
  {#if aside}<span class="acts">{@render aside()}</span>{/if}
</div>

<style>
  .sec {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 6px 0 -8px;
    min-width: 0;
  }
  .pill {
    margin: 0;
    font: 700 12px var(--mono);
    color: var(--ink);
    background: var(--s2);
    padding: 3px 8px;
    border-radius: 4px;
    white-space: nowrap;
  }
  .n {
    font: 12px var(--mono);
    color: var(--ink2);
  }
  .rule {
    flex: 1;
    min-width: 12px;
    border-top: 1px dashed var(--rule);
  }
  .hint {
    font: 11.5px var(--mono);
    color: var(--dim);
    text-align: right;
  }
  .acts {
    white-space: nowrap;
    display: flex;
    gap: 14px;
    align-items: baseline;
    font: 12.5px var(--sans);
  }
  .acts :global(.lnk) {
    font-size: 12.5px;
  }
  @media (max-width: 700px) {
    .hint {
      display: none;
    }
    .sec {
      flex-wrap: wrap;
      row-gap: 0;
    }
    .acts {
      gap: 12px;
    }
  }
</style>
