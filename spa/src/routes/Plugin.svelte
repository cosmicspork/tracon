<script lang="ts">
  // One plugin's page, framed, and nothing else: no heading, no channel
  // picker, no padding, so the page has the whole of main. The channel comes
  // from the address (`?channel=`), else the node's default channel when the
  // plugin is offered there, else the first it is offered on
  // (lib/plugin-page.ts); the tab title says which is open.
  //
  // The node serves the page on its own origin, under a capability token
  // minted here, and sandboxed into an opaque origin both by the frame and by
  // the node's answer, so its scripts run with neither this interface's
  // origin nor another plugin's; whatever it asks of its API reaches the
  // plugin as the operator's request. Opening it starts the plugin if it is
  // not running, and says so meanwhile. Popups and top-level
  // navigation stay off: the frame cannot take this page with it. It may
  // write the clipboard on a user gesture, never read it.
  import { api } from '../lib/api'
  import { navigation } from '../lib/navigation.svelte'
  import { markSide } from '../lib/markSide.svelte'
  import { bridgeFrameChrome, browserChromeEnv, currentMark, markedFrameUrl } from '../lib/plugin-chrome'
  import { PLUGIN_FRAME_ALLOW, PLUGIN_FRAME_SANDBOX, frameUrl, pageChannel, pluginTabTitle } from '../lib/plugin-page'
  import { bridgeFrameTheme, currentTheme, themedFrameUrl } from '../lib/plugin-theme'
  import { router } from '../lib/router.svelte'
  import { store } from '../lib/store.svelte'
  import { surface } from '../lib/surface.svelte'
  import type { PluginUiOpen } from '../lib/types'

  let { name }: { name: string } = $props()

  let opened = $state<PluginUiOpen | null>(null)
  let error = $state<string | null>(null)
  let frame = $state<HTMLIFrameElement | null>(null)
  /** The frame's address with this page's theme, fixed when it opens: a
      later change is posted to it (lib/plugin-theme.ts), not a reload. */
  let src = $state('')
  /** Whether the frame has loaded. Until it has, it stays hidden over this
      page's background: WKWebView paints a framed page white until its first
      styled paint, which on a cold load is long enough to flash. */
  let loaded = $state(false)
  /** Whether the page in the frame answered the chrome message
      (lib/plugin-chrome.ts): it keeps the mark's corner clear itself, so on
      a phone it gets the full height, with the mark floating over it. */
  let full = $state(false)

  // What the node says of its plugins now, not what it said when the
  // navigation first read them.
  $effect(() => {
    void name
    void navigation.refreshPlugins()
  })

  const summary = $derived(navigation.plugins?.find((p) => p.name === name))
  const title = $derived(summary?.active?.ui_title || name)
  const choice = $derived(
    navigation.plugins === null ? null : pageChannel(router.search, summary, store.node?.default_channel),
  )
  const channel = $derived(choice && 'channel' in choice ? choice.channel : '')

  $effect(() => {
    const plugin = name
    const on = channel
    opened = null
    error = null
    loaded = false
    full = false
    if (!on) return
    api
      .pluginUi(plugin, on)
      .then((o) => {
        if (plugin !== name || on !== channel) return
        src = markedFrameUrl(
          themedFrameUrl(frameUrl(o.url, location.href), currentTheme()),
          currentMark(markSide.side, surface.phone),
        )
        opened = o
      })
      .catch((e) => {
        if (plugin === name && on === channel) error = e instanceof Error ? e.message : String(e)
      })
  })

  $effect(() => {
    if (!channel) return
    const before = document.title
    document.title = pluginTabTitle(opened?.title ?? title, channel)
    return () => {
      document.title = before
    }
  })

  $effect(() => {
    if (frame && opened) return bridgeFrameTheme(frame)
  })

  $effect(() => {
    if (!frame || !opened) return
    const env = browserChromeEnv(
      () => markSide.side,
      (fn) => markSide.onChange(fn),
    )
    return bridgeFrameChrome(frame, (answered) => (full = answered), env)
  })

  const problem = $derived(choice && 'error' in choice ? choice.error : error)
  /** Whether the plugin is running on the channel, so opening it is quick;
      otherwise the node starts it first. */
  const running = $derived(summary?.instances.some((i) => i.channel === channel && i.state === 'ready') ?? false)
</script>

<div class="plugin" class:full>
  {#if problem}
    <div class="state" role="alert">
      <div class="banner crit">{title} <b>· {problem}</b></div>
      <a class="lnk" href="/plugins">All plugins</a>
    </div>
  {:else if opened}
    <!-- Never allow-same-origin: the page is on this interface's own origin. -->
    <iframe
      bind:this={frame}
      title={opened.title}
      {src}
      class:loaded
      onload={() => (loaded = true)}
      sandbox={PLUGIN_FRAME_SANDBOX}
      allow={PLUGIN_FRAME_ALLOW}
    ></iframe>
  {:else}
    <div class="state"><div class="empty">{running ? 'Opening' : 'Starting'} {title}…</div></div>
  {/if}
</div>

<style>
  /* main gives this screen no padding (App.svelte, .full), so the frame
     fills everything beside the rail. On a phone it ends above a --bg strip
     that holds the navigation mark, so the mark never covers the plugin's own
     controls, unless the page answered the chrome message (.full): then it
     keeps that corner clear itself and has the whole height. */
  .plugin {
    display: grid;
    height: 100dvh;
    min-height: 0;
  }
  @media (max-width: 700px) {
    .plugin {
      height: calc(100dvh - 82px - env(safe-area-inset-bottom));
    }
    .plugin.full {
      height: 100dvh;
    }
  }
  iframe {
    display: block;
    width: 100%;
    height: 100%;
    border: 0;
    border-radius: 0;
    background: var(--bg);
    visibility: hidden;
  }
  iframe.loaded {
    visibility: visible;
  }
  .state {
    display: grid;
    place-content: center;
    justify-items: center;
    gap: 12px;
    padding: 24px;
    text-align: center;
  }
</style>
