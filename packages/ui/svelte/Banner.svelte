<script lang="ts">
  // `.banner`: a line across the page. `tone` crit is refusal and failure,
  // ok a confirmation, info news that needs nothing, dim something quiet that
  // persists; the default is plain. `detail` is the bold part after the lead;
  // `action` sits after it. With an `icon` (a glyph, as @tracon/ui/icons names
  // them) it is a status line (base.css): the icon in the tone's colour, the
  // text in ink (a <strong> in it is the lead, in the tone's colour), the
  // action on the right and `more` under the text.
  import type { Snippet } from 'svelte'

  let {
    tone = '',
    icon,
    detail,
    role,
    action,
    more,
    children,
    class: extra = '',
    ...rest
  }: {
    tone?: '' | 'dim' | 'crit' | 'ok' | 'info'
    icon?: string
    detail?: string
    /** `alert` for a failure the reader should hear at once, `status` for news. */
    role?: 'alert' | 'status'
    action?: Snippet
    /** With an icon: more under the text, such as technical details. */
    more?: Snippet
    children?: Snippet
    /** More classes, for the page's own placing. */
    class?: string
    [attr: `data-${string}`]: string | undefined
  } = $props()
</script>

{#if icon}
  <div class="banner {tone} {extra}" {role} {...rest}>
    <span class="gi" aria-hidden="true">{icon}</span>
    <span class="txt">{@render children?.()}{#if detail}{' '}<b>· {detail}</b>{/if}</span>
    {#if action}<span class="act">{@render action()}</span>{/if}
    {#if more}<div class="more">{@render more()}</div>{/if}
  </div>
{:else}
  <div class="banner {tone} {extra}" {role} {...rest}>
    {@render children?.()}{#if detail}{' '}<b>· {detail}</b>{/if}{#if action}{' '}{@render action()}{/if}
  </div>
{/if}

<style>
  .banner b {
    overflow-wrap: anywhere;
  }
  .banner:not(:has(> .gi)) :global(.lnk) {
    margin-left: 8px;
    font-size: 12.5px;
  }
  .banner > .act :global(.lnk) {
    font-size: 12.5px;
  }
</style>
