// @tracon/ui/svelte: Tracon's shared Svelte 5 components. Each uses only the
// tokens and base classes of @tracon/ui (import '@tracon/ui/index.css' once),
// takes its data as props, and reads nothing from a node.
export { default as Row } from './Row.svelte'
export { default as SideButton } from './SideButton.svelte'
export { default as Banner } from './Banner.svelte'
export { default as Empty } from './Empty.svelte'
export { default as SectionHeader } from './SectionHeader.svelte'
export { default as Segmented } from './Segmented.svelte'
export { default as Toggle } from './Toggle.svelte'
export { default as LoadGate } from './LoadGate.svelte'
export { default as Placeholder } from './Placeholder.svelte'
export { default as WordDiff } from './WordDiff.svelte'
export { default as Bloom } from './Bloom.svelte'
export { default as Card, CARD_SCOPE } from './Card.svelte'
export { default as Help } from './Help.svelte'
export { default as SectionNav } from './SectionNav.svelte'

/** A row's state, as `Row`'s `tone` and base.css's `.tone-*` classes draw it. */
export type RowTone = 'wait' | 'run' | 'ok' | 'crit' | 'dim' | 'none'
