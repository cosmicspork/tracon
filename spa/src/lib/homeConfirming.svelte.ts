// The confirmation another node asked home for, shown in place of the
// interface (`routes/HomeConfirm.svelte`). Held through a sign-in at home,
// like a device approval (`approving.svelte.ts`).

import { stashedHomeConfirm, stashHomeConfirm, type HomeConfirmAsk } from './homeConfirm'

class HomeConfirming {
  ask = $state<HomeConfirmAsk | null>(stashedHomeConfirm())
}

export const homeConfirming = new HomeConfirming()

export function openHomeConfirm(ask: HomeConfirmAsk): void {
  stashHomeConfirm(ask)
  homeConfirming.ask = ask
}

export function closeHomeConfirm(): void {
  stashHomeConfirm(null)
  homeConfirming.ask = null
}
