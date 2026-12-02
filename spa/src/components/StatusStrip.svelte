<script lang="ts">
  // The node's and this page's conditions as one strip above the page (see
  // lib/statusStrip.ts for which, in what order and colour). The restart
  // line's control is the same one Settings › System › Restart has.
  import { Banner } from '@tracon/ui/svelte'
  import RestartAction from './RestartAction.svelte'
  import type { StatusLine } from '../lib/statusStrip'

  let { lines, onretry }: { lines: StatusLine[]; onretry: () => void } = $props()
</script>

{#if lines.length}
  <div class="strip" role="status">
    {#each lines as line (line.key)}
      <Banner tone={line.tone} icon={line.icon} data-line={line.key}>
        <strong>{line.what}</strong> {line.detail}
        {#snippet action()}
          {#if line.action?.kind === 'link'}
            <a class="lnk" href={line.action.href}>{line.action.label}</a>
          {:else if line.action?.kind === 'reload'}
            <button class="lnk" type="button" onclick={() => location.reload()}>Reload</button>
          {:else if line.action?.kind === 'retry'}
            <button class="lnk" type="button" onclick={onretry}>Retry now</button>
          {:else if line.action?.kind === 'restart'}
            <RestartAction />
          {/if}
        {/snippet}
        {#snippet more()}
          {#if line.details}
            <details>
              <summary>technical details</summary>
              <div class="tech">
                {#each line.details as [k, v] (k)}<b>{k}</b><span>{v}</span>{/each}
              </div>
            </details>
          {/if}
        {/snippet}
      </Banner>
    {/each}
  </div>
{/if}

<style>
  /* Each line is @tracon/ui's banner with an icon; the strip squares their
     corners and rounds its own right ones. */
  .strip {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .strip > :global(.banner) {
    border-radius: 0;
  }
  .strip > :global(.banner:first-child) {
    border-top-right-radius: 8px;
  }
  .strip > :global(.banner:last-child) {
    border-bottom-right-radius: 8px;
  }
  .strip > :global(.banner > .more:empty) {
    display: none;
  }
  details {
    margin-top: 6px;
  }
  summary {
    cursor: pointer;
    color: var(--ink2);
    font-size: 11.5px;
  }
  .tech {
    margin-top: 6px;
    display: grid;
    grid-template-columns: 70px minmax(0, 1fr);
    gap: 3px 10px;
    font-size: 11.5px;
    color: var(--ink2);
    overflow-wrap: anywhere;
  }
  .tech b {
    font-weight: 400;
    color: var(--dim);
  }
</style>
