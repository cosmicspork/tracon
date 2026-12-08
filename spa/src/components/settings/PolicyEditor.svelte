<script lang="ts">
  // The signed policy, as the Settings card previews it: a unified diff
  // against what is installed, unchanged runs folded, or the whole file. Both
  // are the same CodeMirror editor reviews use, and an edit in either is the
  // text that would be signed.
  import { EditorState } from '@codemirror/state'
  import { EditorView, lineNumbers } from '@codemirror/view'
  import { unifiedMergeView } from '@codemirror/merge'
  import { untrack } from 'svelte'

  let {
    original,
    text,
    mode = 'diff',
    readonly = false,
    label,
    onchange,
  }: {
    /** What the diff is against: the installed bundle, or a peer's. */
    original: string
    /** The text shown, and edited. */
    text: string
    mode?: 'diff' | 'file'
    readonly?: boolean
    label: string
    onchange?: (text: string) => void
  } = $props()

  let host = $state<HTMLDivElement>()

  $effect(() => {
    if (!host) return
    // Rebuilt when the view, the baseline or the lock changes; a keystroke
    // only reports the text.
    const doc = untrack(() => text)
    const view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc,
        extensions: [
          lineNumbers(),
          mode === 'diff'
            ? unifiedMergeView({
                original,
                mergeControls: false,
                highlightChanges: true,
                collapseUnchanged: { margin: 3, minSize: 4 },
              })
            : [],
          EditorView.editable.of(!readonly),
          EditorState.readOnly.of(readonly),
          EditorView.lineWrapping,
          EditorView.contentAttributes.of({ 'aria-label': label }),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) onchange?.(u.state.doc.toString())
          }),
          theme,
        ],
      }),
    })
    return () => view.destroy()
  })

  // The editor takes the interface's tokens rather than bringing a theme.
  const theme = EditorView.theme({
    '&': { backgroundColor: 'var(--s1)', color: 'var(--ink)', font: '12.5px var(--mono)', maxHeight: '32rem' },
    '.cm-scroller': { overflow: 'auto' },
    '.cm-content': { padding: '8px 0' },
    '.cm-gutters': { backgroundColor: 'var(--s1)', color: 'var(--dim)', border: 'none', paddingRight: '6px' },
    '.cm-activeLine': { backgroundColor: 'var(--s2)' },
    '.cm-activeLineGutter': { backgroundColor: 'var(--s2)' },
    '&.cm-focused': { outline: 'none' },
    '.cm-changedLine': { backgroundColor: 'var(--wash-ok)' },
    '.cm-deletedChunk': { backgroundColor: 'var(--wash-crit)', color: 'var(--ink2)' },
    '.cm-changedText': { backgroundColor: 'var(--wash-ok)' },
    '.cm-collapsedLines': { background: 'var(--s2)', color: 'var(--ink2)', font: '12px var(--mono)' },
    '.cm-selectionBackground': { backgroundColor: 'var(--s3)' },
    '.cm-cursor': { borderLeftColor: 'var(--acc)' },
  })
</script>

<div class="editor" bind:this={host}></div>

<style>
  .editor {
    border-radius: 4px;
    overflow: hidden;
    background: var(--s1);
  }
</style>
