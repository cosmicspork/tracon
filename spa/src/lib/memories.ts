import { ICON } from './icons'

/** The glyph a memory's row leads with, by its kind; a kind the interface
 *  does not know reads as a memory. */
export function memoryIcon(kind: string): string {
  switch (kind) {
    case 'directive':
      return ICON.operator
    case 'fact':
      return ICON.read
    case 'lesson':
      return ICON.memory
    case 'episode':
      return ICON.duration
    default:
      return ICON.memory
  }
}
