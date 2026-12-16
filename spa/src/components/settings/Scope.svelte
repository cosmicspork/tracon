<script lang="ts" module>
  import { CARD_SCOPE } from '@tracon/ui/svelte'
  /** The context `Card` reads its scope from (@tracon/ui's CARD_SCOPE). */
  export const SCOPE_KEY = CARD_SCOPE
</script>

<script lang="ts">
  // What the settings cards inside apply to (#1300): every node, the nodes
  // holding a channel, one named node, or this device. The tab says it once
  // (its intro line or picker); a `Card` names a scope in its heading only
  // when its own differs from this one (#1576).
  import { setContext, type Snippet } from 'svelte'

  let { label, children }: { label: string; children: Snippet } = $props()
  setContext(SCOPE_KEY, () => label)
</script>

{@render children()}
