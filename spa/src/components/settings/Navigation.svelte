<script lang="ts">
  // Settings › This device › Navigation: the order of the rail and the phone
  // mark's petals, which side of a phone the mark sits on, what is shown, and which plugin pages are in it (lib/nav.ts). Every
  // change applies at once and is kept on this device for this node.
  // Reordering is by buttons, so it works by keyboard and on a phone.
  import NavIcon from '../NavIcon.svelte'
  import PluginIcon from '../PluginIcon.svelte'
  import { addable, BUILT_IN_INFO, entryKey, isDefaultNav, LINK_ICONS, pluginIconUrl, type NavEntry } from '../../lib/nav'
  import { ICON } from '../../lib/icons'
  import { navigation } from '../../lib/navigation.svelte'
  import { markSide } from '../../lib/markSide.svelte'
  import { surface } from '../../lib/surface.svelte'
  import { Card, Segmented } from '@tracon/ui/svelte'

  /** What Add offers. Plugin pages today; built so other kinds can join. */
  const offers = $derived(
    addable(navigation.list, navigation.plugins ?? []).map((p) => ({
      key: `plugin:${p.name}`,
      label: p.active?.ui_title || p.name,
      detail: `plugin · ${p.name}`,
      icon: pluginIconUrl(p),
      add: () => navigation.addPlugin(p.name),
    })),
  )
  let picking = $state(false)
  // An app link being typed (Labs `app-links`).
  let linking = $state(false)
  let linkName = $state('')
  let linkUrl = $state('')
  let linkIcon = $state<string>(LINK_ICONS[0].icon)
  let linkError = $state<string | null>(null)
  function saveLink(e: SubmitEvent) {
    e.preventDefault()
    linkError = navigation.addLink(linkName, linkUrl, linkIcon)
    if (linkError) return
    linking = false
    linkName = ''
    linkUrl = ''
    linkIcon = LINK_ICONS[0].icon
  }

  $effect(() => {
    void navigation.refreshPlugins()
  })

  function label(e: NavEntry): string {
    if (e.kind === 'builtin') return BUILT_IN_INFO[e.id].label
    if (e.kind === 'link') return e.name
    const p = navigation.plugins?.find((x) => x.name === e.name)
    return p?.active?.ui_title || e.name
  }
  function missing(e: NavEntry): string | null {
    if (e.kind === 'link') return navigation.links ? new URL(e.url).host : 'not shown while App links is off in Labs'
    if (e.kind !== 'plugin' || navigation.plugins === null) return null
    const p = navigation.plugins.find((x) => x.name === e.name)
    if (!p || p.state === 'removed') return 'not installed; shown again once it is'
    if (!p.active?.ui) return 'has no page in its active build'
    if (!(p.offered_on?.length ?? 0)) return 'not offered on any channel'
    return null
  }
  function icon(e: NavEntry) {
    if (e.kind === 'builtin') return { builtin: e.id, icon: null }
    if (e.kind === 'link') return { builtin: null, icon: null, glyph: ICON[e.icon] }
    const p = navigation.plugins?.find((x) => x.name === e.name)
    return { builtin: null, icon: p ? pluginIconUrl(p) : null }
  }
</script>

<Card title="Navigation" note="The rail, and the mark's petals on a phone, on this device. The first six shown are petals; the rest are under More.">
  {#if surface.phone}
    <div class="side">
      <span class="label">Mark side</span>
      <Segmented
        label="Mark side"
        options={[
          { value: 'left', label: 'Left' },
          { value: 'right', label: 'Right' },
        ]}
        value={markSide.side}
        onchange={(side) => markSide.set(side)}
      />
    </div>
  {/if}
  <ol class="srows entries" aria-label="Navigation entries">
    {#each navigation.list as e, i (entryKey(e))}
      {@const name = label(e)}
      {@const why = missing(e)}
      <li class="srow" class:hidden={e.hidden}>
        <span class="ic"><NavIcon entry={icon(e)} /></span>
        <span class="name"><b>{name}</b>{#if why}<small class="note">{why}</small>{/if}</span>
        <span class="acts">
          <button class="lnk" type="button" disabled={i === 0} onclick={() => navigation.move(i, -1)} aria-label="Move {name} up">Move up</button>
          <button class="lnk" type="button" disabled={i === navigation.list.length - 1} onclick={() => navigation.move(i, 1)} aria-label="Move {name} down">Move down</button>
          {#if e.kind === 'builtin' && e.id === 'home'}
            <span class="fixed">always shown</span>
          {:else}
            <label class="shown">
              <input class="ck" type="checkbox" checked={!e.hidden} onchange={(ev) => navigation.hide(i, !ev.currentTarget.checked)} />
              <span>Shown</span>
            </label>
          {/if}
          {#if e.kind === 'plugin'}
            <button class="lnk" type="button" onclick={() => navigation.removePlugin(e.name)} aria-label="Remove {name} from navigation">Remove</button>
          {:else if e.kind === 'link'}
            <button class="lnk" type="button" onclick={() => navigation.removeLink(e.url)} aria-label="Remove {name} from navigation">Remove</button>
          {/if}
        </span>
      </li>
    {/each}
    <li class="srow settings">
      <span class="ic"><NavIcon entry={{ builtin: 'settings', icon: null }} /></span>
      <span class="name"><b>Settings</b><small class="note">fixed: always last</small></span>
    </li>
  </ol>

  <div class="foot">
    {#if picking}
      <div class="picker" role="group" aria-label="Add to navigation">
        {#each offers as o (o.key)}
          <button
            class="btn"
            type="button"
            onclick={() => {
              o.add()
              picking = false
            }}
          >
            <PluginIcon src={o.icon} size={15} />
            {o.label}
            <small>{o.detail}</small>
          </button>
        {:else}
          <span class="note">Nothing to add: every plugin with a page is in the list.</span>
        {/each}
        <button class="lnk" type="button" onclick={() => (picking = false)}>Cancel</button>
      </div>
    {:else if linking}
      <form class="link" onsubmit={saveLink} aria-label="Add an app link">
        <label>Name <input class="input" bind:value={linkName} maxlength="40" placeholder="Workboard" /></label>
        <label>Address <input class="input mono" bind:value={linkUrl} type="url" placeholder="https://board.example.com" spellcheck="false" /></label>
        <div class="icons" role="radiogroup" aria-label="Icon">
          {#each LINK_ICONS as i (i.icon)}
            <label class="linkicon" class:sel={linkIcon === i.icon} title={i.label}>
              <input type="radio" name="link-icon" value={i.icon} bind:group={linkIcon} aria-label={i.label} />
              <span aria-hidden="true">{ICON[i.icon]}</span>
            </label>
          {/each}
        </div>
        {#if linkError}<p class="note crit" role="alert">{linkError}</p>{/if}
        <span class="note">It opens in a new tab.</span>
        <button class="btn" type="submit">Add link</button>
        <button class="lnk" type="button" onclick={() => ((linking = false), (linkError = null))}>Cancel</button>
      </form>
    {:else}
      <button class="btn" type="button" onclick={() => (picking = true)}>Add</button>
      {#if navigation.links}<button class="btn" type="button" onclick={() => (linking = true)}>Add an app link</button>{/if}
    {/if}
    <button class="lnk" type="button" disabled={isDefaultNav(navigation.list)} onclick={() => navigation.reset()}>Reset to default</button>
  </div>
</Card>

<style>
  .side {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 14px;
    margin-bottom: 12px;
  }
  .side .label {
    font-weight: 500;
  }
  .entries {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .entries > li {
    display: grid;
    grid-template-columns: 20px minmax(0, 1fr) auto;
    gap: 12px;
    padding: 8px 12px;
  }
  li.hidden .name b,
  li.hidden .ic {
    color: var(--dim);
  }
  .ic {
    display: flex;
    color: var(--ink2);
  }
  .ic :global(svg),
  .ic :global(img) {
    width: 17px;
    height: 17px;
  }
  .ic :global(svg) {
    stroke: currentColor;
    fill: none;
    stroke-width: 1.7;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .name {
    display: grid;
    gap: 1px;
    min-width: 0;
  }
  .name b {
    font-weight: 500;
  }
  .name small {
    font-size: 12px;
    color: var(--dim);
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: 4px 14px;
  }
  .shown {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    color: var(--ink2);
  }
  .fixed {
    font: 12.5px var(--sans);
    color: var(--dim);
  }
  .foot,
  .picker {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 14px;
    margin-top: 10px;
  }
  .picker {
    margin-top: 0;
  }
  .link {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: 10px 14px;
  }
  .link > label {
    display: grid;
    gap: 4px;
    font-size: 13px;
    color: var(--ink2);
  }
  .link .note {
    flex-basis: 100%;
    margin: 0;
  }
  .icons {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .linkicon {
    position: relative;
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border: 1px solid transparent;
    border-radius: 6px;
    font: 16px var(--mono);
    color: var(--ink2);
    cursor: pointer;
  }
  .linkicon input {
    position: absolute;
    inset: 0;
    margin: 0;
    opacity: 0;
    cursor: pointer;
  }
  .linkicon.sel {
    border-color: var(--acc);
    color: var(--ink);
  }
  .linkicon:focus-within {
    outline: 2px solid var(--acc);
    outline-offset: 1px;
  }
  .picker .btn {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }
  .picker small {
    font: 11.5px var(--mono);
    color: var(--ink2);
  }
  @media (max-width: 700px) {
    li {
      grid-template-columns: 20px minmax(0, 1fr);
    }
    .acts {
      grid-column: 1 / -1;
      justify-content: flex-start;
    }
  }
</style>
