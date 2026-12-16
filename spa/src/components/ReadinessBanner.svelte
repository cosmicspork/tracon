<script lang="ts">
  // Where a repository stands for each kind of session, before one is spent
  // finding out: an investigation needs only somewhere to run; verifying adds
  // checks; publishing adds a forge credential. A ready repository says
  // nothing. One that is not gets a banner naming each gap once, under the
  // first path it stops, so a missing credential never reads as a reason not
  // to investigate.
  import { api } from '../lib/api'
  import { allGaps, headline, remedy, unready } from '../lib/readiness'
  import { repoLabel } from '../lib/repo'
  import type { RepoReadiness } from '../lib/types'
  import { codeSpans } from '../lib/markdown'
  import { ICON } from '../lib/icons'

  let {
    channel,
    repo,
    workItem = null,
    view = $bindable(null),
    inbox = false,
  }: {
    channel: string
    repo: string
    workItem?: string | null
    /** The node's answer, for a launcher that must not start what it refuses. */
    view?: RepoReadiness | null
    /** Drawn as the top line of the composer's box: a dim note while a start
     *  can still go ahead, red when it cannot. */
    inbox?: boolean
  } = $props()
  let timer: ReturnType<typeof setTimeout> | undefined

  $effect(() => {
    const key = [channel, repo.trim(), workItem]
    clearTimeout(timer)
    view = null
    if (!key[0] || !key[1]) return
    // Typed paths change a keystroke at a time; ask once they settle.
    timer = setTimeout(async () => {
      try {
        const answer = await api.readiness(channel, repo.trim(), workItem)
        if (answer.channel === channel && answer.repo === repo.trim()) view = answer
      } catch {
        view = null
      }
    }, 300)
    return () => clearTimeout(timer)
  })

  const blocked = $derived(view ? unready(view) : [])
</script>

{#if view && blocked.length && inbox}
  <div class="cbanner" class:crit={blocked[0] === 'investigate'} data-testid="readiness">
    <span class="gi" aria-hidden="true">{blocked[0] === 'investigate' ? ICON.failed : ICON.warning}</span>
    <span class="txt">
      <span>{headline(view)} · {repoLabel(view.repo)} on {view.channel}</span>
      {#each allGaps(view) as { purpose, gap } (purpose + gap.key)}
        {@const fix = remedy(gap.key)}
        <i><span class="path">{purpose}</span> {@html codeSpans(gap.message)}{#if fix}. <a class="lnk" href={fix.href}>{fix.label}</a>{/if}</i>
      {/each}
    </span>
  </div>
{:else if view && blocked.length}
  <div class="banner ready" class:crit={blocked[0] === 'investigate'}>
    {headline(view)} <b>· {repoLabel(view.repo)} on {view.channel}</b>
    {#each allGaps(view) as { purpose, gap } (purpose + gap.key)}
      {@const fix = remedy(gap.key)}
      <i><span class="path">{purpose}</span> {@html codeSpans(gap.message)}{#if fix}. <a href={fix.href}>{fix.label}</a>{/if}</i>
    {/each}
  </div>
{/if}

<style>
  .cbanner {
    display: grid;
    grid-template-columns: 18px minmax(0, 1fr);
    gap: 8px;
    align-items: baseline;
    padding: 9px 14px;
    font: 12.5px/1.5 var(--sans);
    color: var(--ink2);
    border-radius: 10px 10px 0 0;
    background: var(--wash-dim);
    box-shadow: inset 3px 0 0 var(--dim);
  }
  .cbanner.crit {
    background: var(--wash-crit);
    box-shadow: inset 3px 0 0 var(--crit);
    color: var(--ink);
  }
  .cbanner .gi {
    text-align: center;
  }
  .cbanner.crit .gi {
    color: var(--crit);
  }
  .cbanner .txt {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .cbanner i {
    display: block;
    font-style: normal;
    margin-top: 2px;
  }
  .cbanner .lnk {
    font-size: 12px;
  }
  .ready i {
    overflow-wrap: anywhere;
  }
  .path {
    color: var(--wait);
    margin-right: 4px;
  }
  .crit .path {
    color: var(--crit);
  }
  /* Amber is for waiting on you; a gap in the box is named in ink. */
  .cbanner:not(.crit) .path {
    color: var(--ink);
  }
</style>
