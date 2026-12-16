<script lang="ts">
  // Enrollment has one live home: administrator-gated Mesh administration in
  // Settings. This route explains the trust and data boundary without leaving
  // a second live invitation flow behind.
  import { Banner } from '@tracon/ui/svelte'
  import { ICON } from '../lib/icons'
  import { store } from '../lib/store.svelte'

  const meshReady = $derived(store.mesh !== null && store.mesh.hub.state !== 'disabled')
  const local = $derived(store.node?.loopback ?? false)
</script>

<div class="enroll">
  <div class="phead"><a class="lnk" href="/settings#everywhere">‹ Everywhere</a><h1 class="h4">Enroll a node</h1></div>
  <p class="lede">Add a peer to the mesh. It keeps its own configuration, logins and sessions.</p>

  {#if !meshReady}
    <Banner tone="dim" icon={ICON.warning}>
      <strong>No mesh hub is configured</strong> Set up the serving node’s hub before enrolling another node.
      {#snippet action()}<a class="lnk" href="/settings#everywhere">Settings › Everywhere</a>{/snippet}
    </Banner>
  {:else}
    <section class="card">
      <div class="chead"><b>Enrollment is managed in Settings › Everywhere</b></div>
      <p>Invitations are issued from Mesh administration on the serving node.</p>
      <a class="btn p" href="/settings#everywhere">Open Mesh administration</a>
      {#if !local}
        <p class="note">Remote: open Mesh administration on the node itself.</p>
      {/if}
    </section>

    <section class="card">
      <div class="chead"><b>Steps</b></div>
      <ol class="steps" aria-label="Enrollment steps">
        <li class="step">
          <span class="si"><span class="sn">1</span></span>
          <span class="tx">
            <span class="st">Prepare a scoped invitation: choose exactly what the new node can read</span>
            <span class="sd"><code>@mesh</code> is always included. Add a work channel only to share its work and key.</span>
            <span class="sd">No tokens, credentials or sessions are transferred. The peer needs its own provider to run work.</span>
          </span>
        </li>
        <li class="step">
          <span class="si"><span class="sn">2</span></span>
          <span class="tx">
            <span class="st">Verify fingerprints before admitting the peer</span>
            <span class="sd">Compare fingerprints over a trusted path. Admit only an exact match.</span>
          </span>
        </li>
        <li class="step">
          <span class="si"><span class="sn">3</span></span>
          <span class="tx">
            <span class="st">Admit the connected peer</span>
            <span class="sd">Once admitted, the node is a connected mesh peer with only <code>@mesh</code> and the selected channel keys. See its state in <a class="lnk" href="/settings#everywhere">Settings › Everywhere</a>.</span>
          </span>
        </li>
      </ol>
    </section>
  {/if}
</div>

<style>
  .enroll {
    display: grid;
    gap: 12px;
    max-width: 680px;
  }
  .enroll .h4 {
    margin: 0;
  }
  .lede {
    margin: 0;
    color: var(--dim);
    font-size: 13.5px;
  }
  .enroll p {
    margin: 0;
    color: var(--ink2);
    font-size: 13.5px;
  }
  .enroll p.note {
    color: var(--dim);
    font: 12.5px var(--sans);
  }
  .enroll code {
    color: var(--ink);
  }
  .enroll .card > .btn {
    justify-self: start;
  }
  .enroll .sd .lnk {
    font: inherit;
  }
</style>
