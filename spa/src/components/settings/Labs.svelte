<script lang="ts">
  // Settings › Everywhere › Labs: features that ship turned off, each with a
  // toggle and what turning it on does (node/src/labs.rs). In a mesh that
  // pins the operator key the choice is signed for every node, so only a
  // node holding the key changes it; elsewhere the node keeps it.
  import { onMount } from 'svelte'
  import { Card, Toggle } from '@tracon/ui/svelte'
  import { labs } from '../../lib/labs.svelte'

  let failed = $state<string | null>(null)
  let busy = $state<string | null>(null)

  onMount(() => {
    void labs.load()
  })

  async function toggle(id: string, on: boolean) {
    busy = id
    failed = null
    try {
      await labs.set(id, on)
    } catch (error) {
      failed = error instanceof Error ? error.message : String(error)
      // Show what the node holds, not what the switch was flipped to.
      await labs.load()
    } finally {
      busy = null
    }
  }

  const current = $derived(labs.current)
  const note = $derived(
    current?.scope === 'node'
      ? 'Features still being tried, off until you turn them on. Kept by this node until it joins a mesh that pins the operator key.'
      : 'Features still being tried, off until you turn them on. Each applies on every node, and may change or go in any release.',
  )
</script>

<Card title="Labs" {note}>
  {#if !current}
    <div class="empty">Reading Labs…</div>
  {:else if current.flags.length === 0}
    <div class="empty">Nothing in Labs right now. New features arrive here first, turned off.</div>
  {:else}
    <div class="toggles">
      {#each current.flags as flag (flag.id)}
        <Toggle
          checked={flag.on}
          title={flag.title}
          hint={`${flag.description} Since ${flag.added_in}.`}
          disabled={!current.writable || busy !== null}
          onchange={(on) => toggle(flag.id, on)}
        />
      {/each}
    </div>
    {#if current.refused}<small class="note">{current.refused}.</small>{/if}
  {/if}
  {#if failed}<small class="note crit">{failed}</small>{/if}
</Card>
