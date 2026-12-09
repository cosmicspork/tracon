<script lang="ts" generics="T extends string">
  // A page's sections as one line: a compact Segmented that scrolls sideways
  // rather than wrapping. A section may carry a count, amber only when what
  // it counts waits on the operator (`wait`). Anything after the sections
  // (a filter, a .pick) goes in `children`, on the same line.
  import type { Snippet } from 'svelte'
  import Segmented from './Segmented.svelte'

  let {
    sections,
    value,
    label,
    onchange,
    children,
  }: {
    sections: { value: T; label: string; count?: number; wait?: boolean }[]
    value: T
    /** What the sections are of, for the radiogroup's aria-label. */
    label: string
    onchange: (value: T) => void
    children?: Snippet
  } = $props()
</script>

<nav class="secnav" aria-label={label}>
  <Segmented options={sections} {value} {label} {onchange} compact />
  {@render children?.()}
</nav>
