// The Search card of Settings › Channels (#1670, Labs `channel-embedding`):
// which model embeds a channel, where its text goes, and how far it is.

/** Where text is sent to be embedded. */
export interface EmbedHost {
  host: string
  this_machine: boolean
}

export interface EmbedProvider extends EmbedHost {
  name: string
  /** Embedding models its list names; it may have more. */
  models: string[]
}

/** `GET /api/channels/{name}/embedding`. */
export interface ChannelEmbedding {
  /** Null: whatever the node is set to. `off`, or `<provider>/<model>`. */
  choice: string | null
  /** The model in use on this node; null, keyword search only. */
  model: string | null
  sent_to: EmbedHost | null
  indexed: number
  chunks: number
  error: string | null
  /** What a channel that makes no choice gets here. */
  node_model: string | null
  providers: EmbedProvider[]
}

export const OFF = 'off'

/** Every `<provider>/<model>` to pick from, the one in use included though no list names it. */
export function searchModels(e: ChannelEmbedding): string[] {
  const listed = e.providers.flatMap((p) => p.models.map((m) => `${p.name}/${m}`))
  const chosen = e.choice && e.choice !== OFF && !listed.includes(e.choice) ? [e.choice] : []
  return [...chosen, ...listed]
}

/** The provider of a `<provider>/<model>`, when this node offers it. */
export function providerOf(e: ChannelEmbedding, model: string): EmbedProvider | null {
  return e.providers.find((p) => model.startsWith(`${p.name}/`)) ?? null
}

/** Where a channel's text goes, in the operator's words. */
export function whereTo(at: EmbedHost): string {
  return at.this_machine ? `stays on this machine (${at.host})` : `is sent to ${at.host}`
}

/** What the card's status line says. */
export function searchStatus(e: ChannelEmbedding): { tone: 'ok' | 'run' | 'wait' | 'off'; text: string } {
  if (e.error) return { tone: 'wait', text: `By keyword only: ${e.error}` }
  if (!e.model) return { tone: 'off', text: 'By keyword only' }
  const of = `${e.indexed} of ${e.chunks} chunk${e.chunks === 1 ? '' : 's'} indexed`
  return e.indexed < e.chunks ? { tone: 'run', text: of } : { tone: 'ok', text: of }
}
