<script lang="ts">
  // A statement as the approval page shows it: highlighted as SQL, each bound
  // `:name` drawn in place with the value it is bound to, so what runs reads
  // as one line rather than a statement and a list of parameters under it.
  import { classHighlighter, highlightCode } from '@lezer/highlight'
  import { sqlPieces } from '../../lib/approval-page'
  import { languageFor } from '../../lib/syntax'

  let { sql, params }: { sql: string; params: unknown } = $props()

  type Span = { text: string; cls: string } | { param: string; value: string } | { br: true }

  const pieces = $derived(sqlPieces(sql, params))
  let spans = $state<Span[] | null>(null)

  $effect(() => {
    const ps = pieces
    let gone = false
    void languageFor('statement.sql').then((lang) => {
      if (gone) return
      const out: Span[] = []
      for (const p of ps) {
        if (p.kind === 'param') {
          out.push({ param: p.name, value: p.value })
          continue
        }
        if (!lang) {
          p.text.split('\n').forEach((t, i) => {
            if (i) out.push({ br: true })
            out.push({ text: t, cls: '' })
          })
          continue
        }
        const tree = lang.language.parser.parse(p.text)
        highlightCode(
          p.text,
          tree,
          classHighlighter,
          (text, cls) => out.push({ text, cls }),
          () => out.push({ br: true }),
        )
      }
      spans = out
    })
    return () => {
      gone = true
    }
  })
</script>

<pre class="sql">{#if spans === null}{#each pieces as p, i (i)}{#if p.kind === 'sql'}{p.text}{:else}<span
          class="param"
          title=":{p.name}">{p.value}</span
        >{/if}{/each}{:else}{#each spans as s, i (i)}{#if 'br' in s}{'\n'}{:else if 'param' in s}<span
          class="param"
          title=":{s.param}">{s.value}</span
        >{:else}<span class={s.cls}>{s.text}</span>{/if}{/each}{/if}</pre>

<style>
  .sql {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font: 13px/1.6 var(--mono);
    color: var(--ink);
  }
  .sql :global(.tok-keyword) {
    color: var(--acc);
  }
  .sql :global(.tok-string),
  .sql :global(.tok-number),
  .sql :global(.tok-bool),
  .sql :global(.tok-null) {
    color: var(--wait);
  }
  .sql :global(.tok-comment) {
    color: var(--dim);
    font-style: italic;
  }
  .sql :global(.tok-typeName) {
    color: var(--ink2);
    font-weight: 600;
  }
  .param {
    background: var(--s2);
    border-radius: 3px;
    padding: 0 4px;
    color: var(--ink);
    font-weight: 700;
  }
</style>
