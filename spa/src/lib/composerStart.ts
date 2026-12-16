// The composer's submit button (#1578): its label always names the action,
// and when it can't be pressed the reason is shown where the problem is. This
// says which of those places describes the button, and the text a pointer
// user gets in its title.

export type StartBlockOn = 'offline' | 'ceiling' | 'repo' | 'prepare'

export interface StartBlock {
  /** Where the reason is shown: the button is described by that element. */
  on: StartBlockOn
  /** The reason, as the button's title. */
  text: string
}

export function startBlock(o: {
  offline: boolean
  atCeiling: boolean
  hasRepo: boolean
  coordinator: boolean
  notWorkable: string | null
  prepBlocked: string | null
}): StartBlock | null {
  if (o.offline) return { on: 'offline', text: 'Offline' }
  if (o.atCeiling) return { on: 'ceiling', text: 'At the daily ceiling' }
  if (!o.hasRepo && !o.coordinator) return { on: 'repo', text: 'Choose a repository' }
  if (o.notWorkable) return { on: 'repo', text: `Cannot run here: ${o.notWorkable}` }
  if (o.prepBlocked) return { on: 'prepare', text: `Cannot prepare: ${o.prepBlocked}` }
  return null
}

export function startLabel(o: {
  busy: boolean
  scheduling: boolean
  item: boolean
  coordinator: boolean
  phase: string
  structured: boolean
}): string {
  if (o.busy) return 'Starting…'
  if (o.scheduling && !o.item && !o.coordinator) return 'Save schedule'
  if (o.item) return `Start ${o.phase}`
  if (o.structured) return 'Plan it'
  return 'Start'
}
