<script lang="ts" module>
  export const SCOPE_KEY = Symbol('settings-scope')
</script>

<script lang="ts">
  // What the settings cards inside apply to (#1300): every node, the nodes
  // holding a channel, one named node, or this device. Each `Card` says it
  // in its heading.
  import { setContext, type Snippet } from 'svelte'

  let { label, children }: { label: string; children: Snippet } = $props()
  setContext(SCOPE_KEY, () => label)
</script>

{@render children()}
