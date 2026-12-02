<script lang="ts">
  import { clock } from '../lib/clock.svelte'
  import { formatAge, formatDuration } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { OFFERS_LINK } from '../lib/recipes'
  import type { RecipeOffer } from '../lib/types'

  let { offer }: { offer: RecipeOffer } = $props()
</script>

<!-- Accepting writes node.toml after a review of what changes, so it stays in
     Settings; this only says an offer is there and routes to it. -->
<a class="qrow gutter tone-wait" href={OFFERS_LINK}>
  <span class="age">{formatAge(offer.received_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{ICON.cost_or_image}</span>
  <span class="body">
    <span class="ti"><em>Recipe offer</em>{offer.sender_name} offers a recipe for <code>{offer.repo}</code></span>
    <span class="qrow-meta"
      ><span><span class="i">{ICON.node_tool}</span>{offer.channel}</span><span
        >lapses in {formatDuration(Math.max(0, offer.expires_ms - clock.now))}</span
      ></span
    >
  </span>
  <span class="side"><span class="act">Review</span></span>
</a>

<style>
  .body,
  .ti {
    display: block;
    min-width: 0;
  }
  .ti code {
    font: 13px var(--mono);
  }
  .act {
    font: 600 13px var(--sans);
    color: var(--acc);
    padding: 0 6px;
  }
</style>
