<script lang="ts">
  import { clock } from '../lib/clock.svelte'
  import { formatAge } from '../lib/format'
  import { ICON } from '../lib/icons'
  import { promotionItems, type Promotion } from '../lib/types'

  let { promotion }: { promotion: Promotion } = $props()

  const items = $derived(promotionItems(promotion))
  const decided = $derived.by(() => {
    try {
      return Object.keys(JSON.parse(promotion.verdicts_json ?? '{}')).length
    } catch {
      return 0
    }
  })
  const kinds = $derived.by(() => {
    const n = new Map<string, number>()
    for (const i of items) n.set(i.kind, (n.get(i.kind) ?? 0) + 1)
    return [...n].map(([k, c]) => `${c} ${k}${c === 1 ? '' : 's'}`).join(', ')
  })
</script>

<!-- After reviews: a batch neither expires nor blocks an agent. -->
<a class="qrow gutter tone-wait" href="/promotions/{promotion.id}">
  <span class="age">{formatAge(promotion.created_ms, clock.now)}</span>
  <span class="gi" aria-hidden="true">{ICON.memory}</span>
  <span class="body">
    <span class="ti"><em>Memory batch</em>{items.length} proposed for {promotion.channel}</span>
    <span class="qrow-meta"><span>{kinds}</span>{#if decided}<span>{decided} of {items.length} decided</span>{/if}</span>
  </span>
  <span class="side"><span class="act">Review</span></span>
</a>

<style>
  .body,
  .ti {
    display: block;
    min-width: 0;
  }
  .act {
    font: 600 13px var(--sans);
    color: var(--acc);
    padding: 0 6px;
  }
</style>
