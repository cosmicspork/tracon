<script lang="ts">
  // A lane's header on Home: @tracon/ui's pill header (the transcript heads
  // its turns with the same one), spaced for the lanes.
  import { SectionHeader } from '@tracon/ui/svelte'
  import type { Snippet } from 'svelte'

  let {
    heading,
    count,
    hint = '',
    aside,
  }: { heading: string; count: number; hint?: string; aside?: Snippet } = $props()
</script>

<SectionHeader variant="pill" detail={count} {hint} {aside} class="lane">{heading}</SectionHeader>

<style>
  :global(.tr-sec.lane) {
    margin: 6px 0 -8px;
  }
</style>
