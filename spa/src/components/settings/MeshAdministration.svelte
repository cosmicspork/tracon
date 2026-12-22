<script lang="ts">
  import { ICON } from '../../lib/icons'
  import { Card } from '@tracon/ui/svelte'
  import { onMount } from 'svelte'
  import { generatedName } from '../../lib/names'
  import { store } from '../../lib/store.svelte'
  import { clock } from '../../lib/clock.svelte'
  import { formatAge, formatDuration } from '../../lib/format'
  import Name from '../Name.svelte'
  import {
    admin,
    type CompatibilityFact,
    type MeshAdministration as Mesh,
    type MeshInvitation,
    type PolicyCompatibility,
  } from '../../lib/admin'

  let data = $state<Mesh | null>(null)
  // Every invitation this node keeps, on load and on any device: the node
  // polls the hub and raises a card when one is answered (#1653).
  let invitations = $state<MeshInvitation[]>([])
  let matched = $state<Record<string, boolean>>({})
  let invitationChannels = $state<string[]>([])
  let shareChannels = $state<string[]>([])
  let shareConfirmed = $state(false)
  let removing = $state<string | null>(null)
  let busy = $state('')
  let error = $state('')
  let note = $state('')
  let lastAction = $state('')
  const inviteActions = ['invite', 'poll', 'admit', 'cancel']
  const feedbackFor = (card: 'members' | 'invite' | 'share') =>
    card === 'invite' ? inviteActions.includes(lastAction) : card === 'share' ? lastAction === 'share' : !inviteActions.includes(lastAction) && lastAction !== 'share'

  async function load() {
    try {
      data = await admin.mesh()
      error = ''
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    }
    await loadInvitations()
  }

  async function loadInvitations() {
    try {
      invitations = (await admin.invitations()).invitations
    } catch {
      // An older node lists none: the page's own invitation still shows.
    }
  }

  // A card answered anywhere moves the queue: read the invitations again.
  const queueKey = $derived(store.queue.waiting.map((p) => p.id).join(','))
  $effect(() => {
    void queueKey
    if (data) void loadInvitations()
  })

  function upsert(next: MeshInvitation) {
    invitations = [next, ...invitations.filter((i) => i.code !== next.code)]
  }

  const STATE_LINE: Record<MeshInvitation['state'], string> = {
    waiting: 'Waiting for a node to join',
    received: 'Fingerprint check required',
    admitted: 'Member admitted',
    rejected: 'Rejected',
    cancelled: 'Cancelled',
    expired: 'Expired',
  }

  async function act(action: string, work: () => Promise<string | void>) {
    if (busy) return
    busy = action
    lastAction = action
    error = ''
    note = ''
    try {
      note = (await work()) ?? ''
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = ''
    }
  }

  function createInvitation() {
    void act('invite', async () => {
      const opened = await admin.createInvitation(invitationChannels)
      upsert(opened)
      return `Invitation ${opened.display_code} is open. It shares only the selected existing channels; this node watches for the joining node.`
    })
  }

  function pollInvitation(invitation: MeshInvitation) {
    void act('poll', async () => {
      const next = await admin.pollInvitation(invitation.code)
      upsert(next)
      return next.state === 'received'
        ? 'A joining node answered. Compare both fingerprints before admitting it.'
        : 'The invitation is still waiting for a joining node.'
    })
  }

  function admitInvitation(invitation: MeshInvitation) {
    if (!matched[invitation.code]) return
    void act('admit', async () => {
      const result = await admin.admitInvitation(invitation.code)
      upsert(result.invitation)
      await load()
      return result.directory_refreshed
        ? result.effect
        : `${result.effect} The hub directory has not refreshed yet: ${result.directory_refresh_error ?? 'unknown error'}`
    })
  }

  function cancelInvitation(invitation: MeshInvitation) {
    void act('cancel', async () => {
      await admin.cancelInvitation(invitation.code)
      await loadInvitations()
      return `Cancelled invitation ${invitation.display_code}.`
    })
  }

  function removeMember(id: string, name: string) {
    void act(`remove:${id}`, async () => {
      const result = await admin.removeMember(id)
      removing = null
      await load()
      return result.directory_refreshed
        ? `${name} was removed. Membership stops future hub routing; data already shared cannot be retracted.`
        : `${name} was removed, but this node has not refreshed its hub directory: ${result.directory_refresh_error ?? 'unknown error'}`
    })
  }

  function listMember(id: string, name: string) {
    void act(`list:${id}`, async () => {
      await admin.listMember(id)
      await load()
      return `${name} is on the mesh's node list now. Every node takes its frames once the list reaches it.`
    })
  }

  function shareWithHub() {
    if (!shareConfirmed || shareChannels.length === 0) return
    void act('share', async () => {
      const result = await admin.shareWithHub(shareChannels)
      shareConfirmed = false
      await load()
      return `${result.effect}: ${result.shared.join(', ')}.`
    })
  }

  const local = $derived(data?.local ?? false)
  const availableChannels = $derived(data?.channels ?? [])
  function comparison<T extends string | number>(
    fact: CompatibilityFact<T>,
    label: string,
    mismatch = 'does not match',
  ) {
    const localValue = fact.local ?? 'unknown'
    const peerValue = fact.peer ?? 'unknown'
    if (fact.state === 'local') return `local ${localValue}`
    if (fact.state === 'compatible') return `${peerValue} · matches local`
    if (fact.state === 'mismatch') {
      return `${peerValue} · local ${localValue}${fact.upgrade_needed ? ' — upgrade needed' : ` — ${mismatch}`}`
    }
    if (fact.peer === null) return `unknown — peer did not advertise ${label}`
    if (fact.local === null) return `unknown — this node has no verified ${label}`
    return `unknown — compatibility could not be determined`
  }

  function receipt(capability: PolicyCompatibility['receipt'], self: boolean) {
    if (capability.state === 'supported') {
      return self ? 'this node supports authenticated policy receipts' : 'peer advertises authenticated policy receipts'
    }
    if (capability.state === 'unsupported') return 'peer explicitly does not support authenticated policy receipts'
    return 'unknown or legacy — peer did not advertise policy receipt support'
  }
  onMount(() => {
    void load()
  })
</script>

{#snippet fact(label: string, mismatch: boolean, text: string)}
  <dt>{label}</dt><dd>{#if mismatch}<span class="chip bad">{text}</span>{:else}{text}{/if}</dd>
{/snippet}

{#if !data || !data.capabilities.invite}
  <Card title="Mesh administration">
    {#snippet actions()}
      <button class="lnk" onclick={() => void load()} disabled={busy !== ''}>Refresh members</button>
    {/snippet}
    {#if error}<p class="note crit" role="alert">{error}</p>{/if}
    {#if !data}
      <p class="dim">Unlock administrator access to see members.</p>
    {:else}
      <div class="empty">No hub. Pair one and restart the node.</div>
    {/if}
  </Card>
{:else}
  <Card title="Members" note={data.inventory_source}>
    {#snippet actions()}
      <button class="lnk" onclick={() => void load()} disabled={busy !== ''}>Refresh members</button>
    {/snippet}
    {#if !local}
      <p class="source">Remote: mesh changes only.</p>
    {/if}
    {#if feedbackFor('members')}
      {#if error}<p class="note crit" role="alert">{error}</p>{/if}
      {#if note}<p class="note ok" role="status">{note}</p>{/if}
    {/if}
    {#if data.members.length}
      <div class="srows members">
        {#each data.members as member (member.id)}
          {@const c = member.compatibility}
          {@const bad = [c.application.state, c.wire.state, c.policy.identity.state, c.policy.bundle.state].includes('mismatch') || (c.harnesses ?? []).some((h) => h.runtime === 'mismatch') || c.runtime === 'mismatch'}
          <article class="qrow gutter tone-{bad ? 'crit' : member.reachable ? 'ok' : 'dim'}">
            <span class="age">{member.self ? 'here' : 'peer'}</span>
            <span class="gi" aria-hidden="true">{ICON.runner}</span>
            <div class="main">
              <div class="ti">{#if bad}<em>Mismatch</em>{/if}{member.self ? member.name : member.name || generatedName('node', member.id)}<span class="sid">{member.self ? 'this node · ' : ''}<Name kind="node" id={member.id} /></span></div>
              <div class="qrow-meta">
                <span class="chip" class:off={!member.reachable}>{member.reachable ? 'reachable' : 'not currently reachable'}</span>
                <span>holds {member.channels.filter((channel) => channel !== '@mesh').join(', ') || 'none reported'}</span>
                {#if member.shows?.length}
                  <span title="Shows these channels' cards, reviews and session records, but holds none of their credentials, repositories, documents or workspaces, and runs none of their sessions">only shows {member.shows.join(', ')}</span>
                {/if}
              </div>
              <dl class="kv two">
                {#if c.harnesses?.length}
                  {#each c.harnesses as h (h.id)}
                    <dt><code>{h.id}</code>{h.default ? ' (default)' : ''}</dt><dd>{#if h.runtime === 'mismatch'}<span class="chip bad">{h.runtime}{h.pinned ? ` · expects ${h.pinned}` : ''}{h.found ? ` · reports ${h.found}` : ''}</span>{:else}{h.runtime}{h.pinned ? ` · expects ${h.pinned}` : ''}{h.found ? ` · reports ${h.found}` : ''}{h.image_state !== 'unknown' ? ` · image ${h.image_state}` : ''}{/if}</dd>
                  {/each}
                {:else}
                  {@render fact('runtime', c.runtime === 'mismatch', `${c.runtime}${c.pinned ? ` · expects ${c.pinned}` : ''}${c.found ? ` · reports ${c.found}` : ''}`)}
                {/if}
                <dt>Models</dt><dd>{c.models.state === 'unknown' ? 'unknown — node has not reported models' : c.models.state === 'none_offered' ? 'none offered' : `${c.models.offered} offered`}</dd>
                {@render fact('app', c.application.state === 'mismatch', comparison(c.application, 'its application version'))}
                {@render fact('wire', c.wire.state === 'mismatch', comparison(c.wire, 'its wire contract'))}
                {@render fact('policy signer', c.policy.identity.state === 'mismatch', comparison(c.policy.identity, 'a policy signing identity', 'trust identity differs'))}
                {@render fact('policy bundle', c.policy.bundle.state === 'mismatch', comparison(c.policy.bundle, 'a policy bundle hash', 'policy rollout needed'))}
                <dt>Policy receipt</dt><dd>{receipt(c.policy.receipt, member.self)}</dd>
              </dl>
              {#if member.listed === false}
                <p class="note unlisted" role="status">
                  The hub lists this node, but the mesh's node list, signed by the operator key, does not: no node takes its frames or grants it a channel.
                  {#if member.declined}
                    You declined it, so its frames are discarded. It waits on Home again only if the hub's record of it changes.
                  {:else}
                    It waits on Home as a card for the mesh, with what can be checked about it.
                  {/if}
                  {#if data.capabilities.sign_node_list}
                    <button class="lnk" onclick={() => listMember(member.id, member.name || member.id)} disabled={busy !== ''}>{busy === `list:${member.id}` ? 'Adding…' : 'Add it to the node list'}</button>
                  {:else}
                    Add it on a node that holds the operator key.
                  {/if}
                </p>
              {/if}
              {#if removing === member.id}
                <div class="remove-confirm">
                  <p class="note crit">Remove <b>{member.name || member.id}</b> from the hub? Shared data can't be retracted.</p>
                  <div class="form-acts">
                    <button class="btn d" onclick={() => removeMember(member.id, member.name || member.id)} disabled={busy !== ''}>{busy === `remove:${member.id}` ? 'Removing…' : 'Confirm removal'}</button>
                    <button class="lnk" onclick={() => (removing = null)} disabled={busy !== ''}>Keep member</button>
                  </div>
                </div>
              {/if}
            </div>
            <span class="side">
              {#if !member.self && (member.channels.includes('@mesh') || member.listed === false) && removing !== member.id}
                <button class="lnk d" onclick={() => (removing = member.id)} disabled={busy !== ''}>Remove member…</button>
              {/if}
            </span>
          </article>
        {/each}
      </div>
    {:else}
      <div class="empty">No node records are available from this node yet.</div>
    {/if}
  </Card>

  <Card title="Add a member" note="Channels the new member receives. Mesh coordination is always included.">
        {#if availableChannels.length}
      <div class="choices">
        {#each availableChannels as channel (channel.name)}
          <label><input type="checkbox" bind:group={invitationChannels} value={channel.name} disabled={busy !== ''} /> {channel.name} <small>{channel.nodes.length} known member{channel.nodes.length === 1 ? '' : 's'}</small></label>
        {/each}
      </div>
    {:else}
      <p class="dim">No channel keys to share.</p>
    {/if}
    <button class="btn" onclick={createInvitation} disabled={busy !== '' || invitationChannels.length === 0}>{busy === 'invite' ? 'Opening invitation…' : 'Create invitation for selected channels'}</button>

    {#each invitations as invitation (invitation.code)}
      <div class="srow invite" data-testid="mesh-invitation"><div class="grow">
        <span><b>{STATE_LINE[invitation.state] ?? invitation.state}</b> · code <code>{invitation.display_code}</code>{#if invitation.created_ms} · opened {formatAge(invitation.created_ms, clock.now)} ago{/if}</span>
        <span>Shares <code>{invitation.channels.filter((channel) => channel !== '@mesh').join(', ') || 'no ordinary channel'}</code>.</span>
        {#if invitation.state === 'waiting'}
          <label class="field url"><span>Invitation URL</span><input class="input mono" readonly value={invitation.url} /></label>
          {#if invitation.qr_svg}
            <div class="qr" aria-label="QR code for the invitation URL">{@html invitation.qr_svg}</div>
          {/if}
        {/if}
        <div class="actions">
          {#if invitation.state === 'waiting'}
            <button class="btn" onclick={() => pollInvitation(invitation)} disabled={busy !== ''}>{busy === 'poll' ? 'Checking…' : 'Check now'}</button>
            <button class="lnk d" onclick={() => cancelInvitation(invitation)} disabled={busy !== ''}>Cancel invitation</button>
          {:else if invitation.state === 'received'}
            <span>Joining node: <code>{invitation.received?.name ?? 'unnamed'} · {invitation.received_fingerprint ?? 'fingerprint unavailable'}</code>{#if invitation.received?.facts}<small>{" · "}{invitation.received.facts}</small>{/if}</span>
            <span>This node: <code>{invitation.own_fingerprint ?? 'fingerprint unavailable'}</code></span>
            {#if invitation.deadline_ms}<span class="dim">It also waits on Home, on every node. The joining node gives up in {formatDuration(Math.max(0, invitation.deadline_ms - clock.now))}.</span>{/if}
            <label class="confirm"><input type="checkbox" bind:checked={matched[invitation.code]} disabled={busy !== ''} /> I compared these fingerprints out of band and they match.</label>
            <button class="btn p" onclick={() => admitInvitation(invitation)} disabled={busy !== '' || !matched[invitation.code]}>{busy === 'admit' ? 'Handing off selected keys…' : 'Confirm and admit this member'}</button>
            <button class="lnk d" onclick={() => cancelInvitation(invitation)} disabled={busy !== ''}>Discard the answer</button>
          {:else if invitation.received}
            <span>Joining node: <code>{invitation.received.name || 'unnamed'} · {invitation.received_fingerprint ?? 'fingerprint unavailable'}</code></span>
          {/if}
        </div>
      </div></div>
    {/each}
    {#if feedbackFor('invite')}
      {#if error}<p class="note crit" role="alert">{error}</p>{/if}
      {#if note}<p class="note ok" role="status">{note}</p>{/if}
    {/if}
  </Card>

  <Card title="Share a channel with the hub" note="The hub gets these channel keys to aggregate summaries. It can't run work.">
    <div class="choices">
      {#each availableChannels as channel (channel.name)}
        <label><input type="checkbox" bind:group={shareChannels} value={channel.name} disabled={busy !== ''} /> {channel.name}</label>
      {/each}
    </div>
    <label class="confirm"><input type="checkbox" bind:checked={shareConfirmed} disabled={busy !== '' || shareChannels.length === 0} /> I understand the selected channel keys are being handed to this hub replica.</label>
    <button class="btn p" onclick={shareWithHub} disabled={busy !== '' || !shareConfirmed || shareChannels.length === 0}>{busy === 'share' ? 'Sharing selected keys…' : 'Share selected channels with hub'}</button>
    <small class="footnote">{data.capabilities.edit_member_channels.reason}</small>
    {#if feedbackFor('share')}
      {#if error}<p class="note crit" role="alert">{error}</p>{/if}
      {#if note}<p class="note ok" role="status">{note}</p>{/if}
    {/if}
  </Card>
{/if}

<style>
  .source, .dim { font: 12.5px var(--sans); color: var(--dim); margin: 0; }
  .choices { display: flex; flex-wrap: wrap; gap: 8px 14px; }
  .choices label, .confirm { display: inline-flex; gap: 7px; align-items: center; color: var(--ink2); }
  .choices small { color: var(--dim); font: 12.5px var(--sans); }
  .invite .grow { display: grid; gap: 7px; }
  .invite span { color: var(--ink2); }
  .qr { width: 132px; height: 132px; padding: 6px; background: #fff; border-radius: 3px; }
  .qr :global(svg) { display: block; width: 132px; height: 132px; }
  .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 9px; }
  .members .qrow { --tone-ground: var(--s2); border-radius: 0 4px 4px 0; }
  .main { min-width: 0; display: grid; gap: 4px; }
  .sid { margin-left: 8px; font: 11.5px var(--mono); color: var(--dim); }
  .main > .kv { margin-top: 4px; }
  .side { display: flex; align-items: baseline; }
  .unlisted { margin: 4px 0 0; }
  .remove-confirm { display: grid; gap: 6px; margin-top: 4px; border-top: 1px solid var(--rule); padding-top: 9px; }
  .remove-confirm p { margin: 0; }
  .choices + .btn, .confirm + .btn { justify-self: start; }
  .footnote { font: 12.5px var(--sans); color: var(--dim); }
  @media (max-width: 700px) {
    .choices { flex-direction: column; align-items: flex-start; }
    .main > .kv.two { grid-template-columns: max-content minmax(0, 1fr); }
  }
</style>
