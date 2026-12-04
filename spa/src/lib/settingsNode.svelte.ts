// Which node Settings' node-scope cards act on (#1299): this one, or a
// peer administered from here. One switcher sets it for every such card
// (`NodePicker`), so a page never shows one node's plugins beside another
// node's restart. A peer runs a change only with the operator's word.

class SettingsNode {
  /** Empty for this node, or a peer's id, as `nodePath` reads it. */
  node = $state('')

  pick(next: string) {
    this.node = next
  }
}

export const settingsNode = new SettingsNode()
