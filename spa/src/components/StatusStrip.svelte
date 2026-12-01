<script lang="ts">
  // The node's and this page's conditions as one strip above the page (see
  // lib/statusStrip.ts for which, in what order and colour). The restart
  // line's control is the same one Settings › System › Restart has.
  import RestartAction from './RestartAction.svelte'
  import type { StatusLine } from '../lib/statusStrip'

  let { lines, onretry }: { lines: StatusLine[]; onretry: () => void } = $props()
</script>

{#if lines.length}
  <div class="strip" role="status">
    {#each lines as line (line.key)}
      <div class="sline {line.tone}" data-line={line.key}>
        <span class="gi" aria-hidden="true">{line.icon}</span>
        <span class="txt"><span class="what">{line.what}</span> {line.detail}</span>
        <span class="act">
          {#if line.action?.kind === 'link'}
            <a class="lnk" href={line.action.href}>{line.action.label}</a>
          {:else if line.action?.kind === 'reload'}
            <button class="lnk" type="button" onclick={() => location.reload()}>Reload</button>
          {:else if line.action?.kind === 'retry'}
            <button class="lnk" type="button" onclick={onretry}>Retry now</button>
          {:else if line.action?.kind === 'restart'}
            <RestartAction />
          {/if}
        </span>
        {#if line.details}
          <details>
            <summary>technical details</summary>
            <div class="tech">
              {#each line.details as [k, v] (k)}<b>{k}</b><span>{v}</span>{/each}
            </div>
          </details>
        {/if}
      </div>
    {/each}
  </div>
{/if}

<style>
  .strip {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .sline {
    display: grid;
    grid-template-columns: 22px minmax(0, 1fr) auto;
    column-gap: 10px;
    align-items: baseline;
    padding: 8px 14px;
    font: 12px/1.45 var(--mono);
    color: var(--ink);
    background: var(--s1);
    box-shadow: inset 3px 0 0 var(--dim);
  }
  .sline:first-child {
    border-top-right-radius: 8px;
  }
  .sline:last-child {
    border-bottom-right-radius: 8px;
  }
  .gi {
    text-align: center;
    font-size: 13px;
  }
  .txt {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .what {
    font-weight: 700;
    margin-right: 2px;
  }
  .act {
    font: 12.5px var(--sans);
    white-space: nowrap;
    display: flex;
    gap: 10px;
    align-items: baseline;
  }
  .act .lnk {
    font-size: 12.5px;
  }
  .sline.crit {
    background: linear-gradient(90deg, var(--wash-crit), transparent 50%), var(--s1);
    box-shadow: inset 3px 0 0 var(--crit);
  }
  .sline.crit .gi,
  .sline.crit .what {
    color: var(--crit);
  }
  .sline.info {
    background: linear-gradient(90deg, var(--wash-run), transparent 50%), var(--s1);
    box-shadow: inset 3px 0 0 var(--acc);
  }
  .sline.info .gi,
  .sline.info .what {
    color: var(--acc);
  }
  .sline.dim {
    color: var(--ink2);
  }
  .sline.dim .gi,
  .sline.dim .what {
    color: var(--ink2);
  }
  .sline.ok {
    background: linear-gradient(90deg, var(--wash-ok), transparent 50%), var(--s1);
    box-shadow: inset 3px 0 0 var(--ok);
  }
  .sline.ok .gi,
  .sline.ok .what {
    color: var(--ok);
  }
  details {
    grid-column: 2 / -1;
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
  /* On a phone the action wraps under the text. */
  @media (max-width: 700px) {
    .sline {
      grid-template-columns: 18px minmax(0, 1fr);
      padding: 8px 10px;
    }
    .act {
      grid-column: 2;
      margin-top: 4px;
      white-space: normal;
    }
  }
</style>
