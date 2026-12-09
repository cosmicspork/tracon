<script lang="ts">
  // Local setup is one path to a task. Home only mounts this card after it has
  // established that no ready, channel-member peer is available to compose on.
  import { setupSteps } from '../lib/firstrun'
  import { modelsForChannel } from '../lib/nodes'
  import { store } from '../lib/store.svelte'
  import { ICON } from '../lib/icons'

  const localChannels = $derived.by(() => {
    const node = store.node
    return node ? store.channels.filter((channel) => !channel.archived && channel.nodes.includes(node.id)) : []
  })
  const modelOffered = $derived.by(() => {
    const node = store.node
    return node !== null && localChannels.some((channel) =>
      modelsForChannel(node, channel.name, store.providers, channel.bindings).length > 0,
    )
  })
  const steps = $derived(
    setupSteps({
      anyProviderConnected: store.providers.some((p) => p.state === 'connected'),
      modelOffered,
      anyChannel: store.channels.some((c) => !c.archived),
      memberChannel: localChannels.length > 0,
      boundaryReady: store.node?.reachable === true && store.node.state === 'ready' && !store.node.harness.mismatch,
    }),
  )
  const left = $derived(steps.filter((s) => !s.done).length)
  const current = $derived(steps.findIndex((s) => !s.done))
  const name = $derived(store.node?.name ?? 'this node')
  const words = ['No', 'One', 'Two', 'Three', 'Four', 'Five']
</script>

<section class="setupcard" aria-labelledby="setup-title">
  <span class="eyebrow">Run here</span>
  <h2 id="setup-title">Set up {name} to run work</h2>
  <p class="lede">
    {words[left] ?? left} step{left === 1 ? '' : 's'} left. The composer appears once a model is offered to a channel this node belongs to.
  </p>
  <ol class="setup-steps">
    {#each steps as s, i (s.title)}
      <li class="setup-step" class:done={s.done} class:now={i === current} class:todo={!s.done && i !== current}>
        <span class="si" aria-hidden="true">{#if s.done}{ICON.passed}{:else}<span class="sn">{i + 1}</span>{/if}</span>
        <span class="tx">
          <a class="st" href={s.href}>{s.title}</a>
          <span class="sd">{s.detail}</span>
        </span>
        {#if i === current}<a class="btn p" href={s.href}>{s.action}</a>{:else}<span></span>{/if}
      </li>
    {/each}
  </ol>
  <div class="alt">
    <span>Have a node already? <a class="lnk" href="/settings#everywhere">Connect {name} to its mesh</a></span>
    <span
      ><span class="ic" aria-hidden="true">{ICON.more}</span> Optional:
      <a class="lnk" href="/settings#device">get prompts as notifications in this browser</a></span
    >
  </div>
</section>

<style>
  .setupcard {
    background: var(--s1);
    border-radius: 10px;
    box-shadow: inset 0 0 0 1px var(--rule);
    padding: 16px 18px 14px;
    max-width: 760px;
  }
  .eyebrow {
    font: 10.5px var(--mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--dim);
  }
  h2 {
    margin: 4px 0 2px;
    font: 700 18px var(--sans);
  }
  .lede {
    color: var(--ink2);
    font-size: 13.5px;
    margin: 0 0 10px;
  }
  .setup-steps {
    list-style: none;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin: 6px 0 4px;
  }
  .setup-step {
    display: grid;
    grid-template-columns: 30px minmax(0, 1fr) auto;
    column-gap: 10px;
    align-items: center;
    padding: 8px 10px;
    border-radius: 6px;
  }
  .si {
    font: 14px var(--mono);
    text-align: center;
  }
  .sn {
    display: inline-flex;
    width: 22px;
    height: 22px;
    border-radius: 50%;
    align-items: center;
    justify-content: center;
    font: 11.5px var(--mono);
    box-shadow: inset 0 0 0 1px var(--rule);
    color: var(--dim);
  }
  .tx {
    min-width: 0;
  }
  .st {
    display: block;
    font-size: 14px;
    color: var(--ink);
    text-decoration: none;
  }
  .st:hover {
    text-decoration: underline;
  }
  .sd {
    display: block;
    font: 11.5px var(--mono);
    color: var(--ink2);
    margin-top: 2px;
  }
  .setup-step.done .st {
    color: var(--ink2);
  }
  .setup-step.done .si {
    color: var(--ok);
  }
  .setup-step.now {
    background: linear-gradient(90deg, var(--wash-run), transparent 60%);
    box-shadow: inset 3px 0 0 var(--acc);
    border-radius: 0 6px 6px 0;
  }
  .setup-step.now .sn {
    box-shadow: none;
    background: var(--acc);
    color: var(--acc-ink);
  }
  .setup-step.now .st {
    font-weight: 700;
  }
  .setup-step.todo {
    opacity: 0.7;
  }
  .setup-step.todo .st {
    color: var(--ink2);
  }
  .btn {
    text-decoration: none;
    white-space: nowrap;
  }
  .alt {
    border-top: 1px dashed var(--rule);
    margin-top: 10px;
    padding-top: 10px;
    display: flex;
    gap: 6px 18px;
    flex-wrap: wrap;
    font-size: 13px;
    color: var(--ink2);
    align-items: baseline;
  }
  .alt .lnk {
    font-size: 13px;
  }
  .ic {
    font-family: var(--mono);
    color: var(--dim);
  }
  @media (max-width: 700px) {
    .setup-step {
      grid-template-columns: 26px minmax(0, 1fr);
    }
    .setup-step .btn {
      grid-column: 2;
      justify-self: start;
      margin-top: 8px;
    }
  }
</style>
