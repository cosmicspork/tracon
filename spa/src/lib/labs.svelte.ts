// The flags as this page last read them, for `labs.on('id')` anywhere in the
// interface. Pure parts are in ./labs.

import { flagOn, labsApi, type Labs } from './labs'

class LabsState {
  current = $state<Labs | null>(null)
  #loading: Promise<void> | null = null

  /** Whether the Labs feature `id` is on. Loads the flags on first use. */
  on(id: string): boolean {
    if (!this.current && !this.#loading) void this.load()
    return flagOn(this.current, id)
  }

  load(): Promise<void> {
    this.#loading = labsApi.get().then(
      (labs) => {
        this.current = labs
      },
      () => {
        /* an older node has no Labs: every flag stays off */
      },
    )
    return this.#loading
  }

  /** Turn `id` on or off; the node's answer replaces what is shown. */
  async set(id: string, on: boolean): Promise<void> {
    this.current = await labsApi.set(id, on)
  }
}

export const labs = new LabsState()
