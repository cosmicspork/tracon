<script lang="ts">
  // Above the composer until the first session starts: what to do, in three
  // steps, each pointing at the part of the bar it means. Where it runs is the
  // bar's runner segment, shown whenever there is a choice.
  import { ICON } from '../lib/icons'

  let { node }: { node: string } = $props()

  const KEY = 'tracon-first-task-dismissed'
  let dismissed = $state(false)
  try {
    dismissed = localStorage.getItem(KEY) === '1'
  } catch {
    /* blocked storage */
  }
  function dismiss() {
    dismissed = true
    try {
      localStorage.setItem(KEY, '1')
    } catch {
      /* blocked storage */
    }
  }
  let more = $state(false)
</script>

{#if !dismissed}
  <section class="guide" aria-labelledby="first-task-title">
    <div class="top">
      <span class="eyebrow">First task</span>
      <span class="acts">
        <button type="button" class="lnk" aria-expanded={more} onclick={() => (more = !more)}>Budgets, approvals and recovery</button>
        <button type="button" class="dis" onclick={dismiss}>dismiss</button>
      </span>
    </div>
    <h2 id="first-task-title">Say what should get done</h2>
    <ol class="hints">
      <li>
        <span class="sn">1</span>
        <span
          >Pick a repository in <span class="chip solid mini want"><span aria-hidden="true">{ICON.repo}</span> choose a repository</span>. {node} clones it
          if it has not yet, or upload a folder from the same picker.</span
        >
      </li>
      <li>
        <span class="sn">2</span>
        <span>Write the task and press <span class="chip solid mini">Start ↵</span>. The rest of the bar has defaults; each label names what it sets.</span>
      </li>
      <li>
        <span class="sn">3</span>
        <span>Follow it in its session. Permission requests and reviews come back here, under <span class="wait">waiting on you</span>.</span>
      </li>
    </ol>
    {#if more}
      <div class="more">
        <p>Token caps are set in the bar's budget. A session stops when it reaches its cap.</p>
        <p>Denied actions don't run. Allowing a request covers only that request.</p>
        <p><b>Stop</b> ends the harness; the workspace and records stay. Nothing publishes before review.</p>
      </div>
    {/if}
  </section>
{/if}

<style>
  .guide {
    background: var(--s1);
    border-radius: 10px;
    box-shadow: inset 0 0 0 1px var(--rule);
    padding: 16px 18px 14px;
  }
  .top {
    display: flex;
    align-items: baseline;
    gap: 12px;
  }
  .eyebrow {
    font: 10.5px var(--mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--dim);
  }
  .acts {
    margin-left: auto;
    display: flex;
    gap: 16px;
    align-items: baseline;
  }
  .acts .lnk {
    font-size: 12.5px;
  }
  .dis {
    background: none;
    border: 0;
    padding: 0;
    color: var(--dim);
    font: 12.5px var(--sans);
    cursor: pointer;
  }
  .dis:hover {
    color: var(--ink);
  }
  h2 {
    margin: 4px 0 2px;
    font: 700 18px var(--sans);
  }
  .hints {
    list-style: none;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 14px;
    margin: 10px 0 2px;
  }
  .hints li {
    display: grid;
    grid-template-columns: 22px minmax(0, 1fr);
    gap: 8px;
    font-size: 13px;
    color: var(--ink2);
    line-height: 1.55;
  }
  .sn {
    display: inline-flex;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    align-items: center;
    justify-content: center;
    font: 11px var(--mono);
    background: var(--s3);
    color: var(--ink);
  }
  /* @tracon/ui's solid chip, as the composer's own pills look. */
  .chip.mini {
    gap: 5px;
    height: 20px;
    padding: 0 8px;
    border-radius: 10px;
    font: 11.5px var(--mono);
    background: var(--s3);
    color: var(--ink);
    vertical-align: 1px;
  }
  .chip.mini.want {
    color: var(--acc);
  }
  .wait {
    color: var(--wait);
  }
  .more {
    margin-top: 10px;
    padding-top: 10px;
    border-top: 1px dashed var(--rule);
    display: grid;
    gap: 4px;
    font-size: 12.5px;
    color: var(--ink2);
  }
  .more p {
    margin: 0;
  }
  @media (max-width: 700px) {
    .hints {
      grid-template-columns: minmax(0, 1fr);
      gap: 8px;
    }
    .top {
      flex-wrap: wrap;
    }
  }
</style>
