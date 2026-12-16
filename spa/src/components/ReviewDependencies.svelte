<script lang="ts">
  // What a review publishes after, each linked with where it stands, and what
  // publishes after it (`submit_review`'s `after`). Nothing when it is in no
  // such order. Then the reviews from the other sessions the same
  // coordinator started, which go with this one (#1289).
  import Name from './Name.svelte'
  import { asked } from '../lib/reviewDependencies'
  import type { ReviewDependencies } from '../lib/types'

  let {
    dependencies,
    checking = false,
  }: {
    dependencies: ReviewDependencies | null | undefined
    /** The forge is being asked whether the ones waiting on a merge have merged. */
    checking?: boolean
  } = $props()

  const after = $derived(dependencies?.after ?? [])
  const before = $derived(dependencies?.before ?? [])
  const goesWith = $derived(dependencies?.with ?? null)
  const together = $derived(goesWith?.reviews ?? [])
</script>

{#if after.length > 0 || before.length > 0}
  <div class="deps m">
    {#each after as d (d.review_id)}
      <span class:ok={d.satisfied} class:wait={!d.satisfied}
        >after <Name kind="review" id={d.review_id} href="/reviews/{d.review_id}" hint={d.title ?? undefined} />
        {#if checking && asked(d)}<span class="spin ring" aria-hidden="true"></span> checking whether it has merged{:else}· {d.says}{/if}</span
      >
    {/each}
    {#each before as d (d.review_id)}
      <span>before <Name kind="review" id={d.review_id} href="/reviews/{d.review_id}" hint={d.title ?? undefined} /></span>
    {/each}
  </div>
{/if}
{#if goesWith && together.length > 0}
  <div class="with m" aria-label="Goes with">
    <span class="h"
      >goes with · started by <Name
        kind="session"
        id={goesWith.coordinator.session_id}
        href="/sessions/{goesWith.coordinator.session_id}"
        hint={goesWith.coordinator.label ?? undefined}
      /></span
    >
    <ul>
      {#each together as r (r.review_id)}
        <li>
          <Name kind="review" id={r.review_id} href="/reviews/{r.review_id}" hint={r.title} />
          {#if r.project}<code>{r.project}</code>{/if}
          <span class="state">{r.state}</span>
          {#if r.order}<span class="order">{r.order}</span>{/if}
        </li>
      {/each}
    </ul>
  </div>
{/if}

<style>
  .ring {
    --spin-duration: 0.8s;
    display: inline-block;
    width: 8px;
    height: 8px;
    margin: 0 2px 0 4px;
    border: 2px solid currentColor;
    border-top-color: transparent;
    border-radius: 50%;
    vertical-align: -1px;
  }
  @media (prefers-reduced-motion: reduce) {
    .ring {
      animation: none;
      border-top-color: currentColor;
    }
  }
  .deps {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 14px;
    font: 12.5px var(--sans);
    color: var(--dim);
    margin: 6px 0 0;
  }
  .with {
    font: 12.5px var(--sans);
    color: var(--dim);
    margin: 6px 0 0;
  }
  .with .h {
    color: var(--ink2);
  }
  .with ul {
    list-style: none;
    margin: 2px 0 0;
    padding: 0;
  }
  .with li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 2px 14px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .order {
    color: var(--wait);
  }
  .ok {
    color: var(--ok);
  }
  .wait {
    color: var(--wait);
  }
</style>
