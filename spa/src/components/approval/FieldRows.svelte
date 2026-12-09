<script lang="ts">
  // The approval page's changes section, one row per field: its name on the
  // left, its value in the middle, an edit link on the right. A field the
  // operator edits turns into a textarea where it sits. On a phone the name
  // and the link share a line and the value goes under them.
  import { wordCounts, wordDiff } from '@tracon/ui/word-diff'
  import { editSummary, markedHtml, proseDiff, type FieldRow } from '../../lib/approval-page'
  import { autogrow } from '../../lib/autogrow'
  import { render } from '../../lib/markdown'

  let {
    rows,
    view,
    editing,
    edited,
    disabled = false,
    value,
    agent,
    onedit,
    oninput,
    onundo,
    ondone,
  }: {
    rows: FieldRow[]
    /** `changes` (marked), `result` (as it will read), `source` (the after text as the plugin writes it). */
    view: 'changes' | 'result' | 'source'
    /** The argument being edited, or null. */
    editing: string | null
    /** The arguments the operator changed. */
    edited: ReadonlySet<string>
    disabled?: boolean
    /** An argument's text as it stands now. */
    value: (argument: string) => string
    /** An argument's text as the agent sent it. */
    agent: (argument: string) => string
    onedit: (argument: string) => void
    oninput: (argument: string, text: string) => void
    onundo: (argument: string) => void
    ondone: () => void
  } = $props()

  const FORMAT_NAME: Record<string, string> = { jira_wiki: 'Jira wiki markup', markdown: 'Markdown' }
  const formatName = (f: string | null) => (f ? (FORMAT_NAME[f] ?? f.replace(/_/g, ' ')) : 'plain text')

  function prose(row: Extract<FieldRow, { kind: 'prose' }>) {
    if (row.afterMd === null) return { html: null, added: 0, removed: 0 }
    if (view === 'result' || row.beforeMd === null) return { html: render(row.afterMd), added: 0, removed: 0 }
    const d = proseDiff(row.beforeMd, row.afterMd)
    return { html: markedHtml(render(d.markdown)), added: d.added, removed: d.removed }
  }
</script>

<div class="rows">
  {#each rows as row, i (i)}
    {@const arg = 'argument' in row ? row.argument : null}
    {@const open = arg !== null && editing === arg}
    <div class="row" class:editing={open} class:wide={row.field === null}>
      {#if row.field !== null}
        <div class="name">
          <span>{row.field}</span>
          {#if open}
            <small>editing{row.kind === 'prose' && row.format ? ` · ${row.format.replace(/_/g, ' ')}` : ''}</small>
          {:else if row.kind === 'prose' && view === 'changes'}
            {@const p = prose(row)}
            {#if p.added || p.removed}<small>+{p.added} −{p.removed} words</small>{/if}
          {/if}
        </div>
      {/if}
      <div class="value">
        {#if open && arg !== null}
          {@const summary = editSummary(agent(arg), value(arg))}
          <label class="lbl" for="edit-{arg}">{arg}, as {formatName(row.kind === 'prose' ? row.format : null)}</label>
          <textarea
            id="edit-{arg}"
            class="grow"
            value={value(arg)}
            use:autogrow={value(arg)}
            {disabled}
            spellcheck="true"
            oninput={(e) => oninput(arg, e.currentTarget.value)}
          ></textarea>
          <div class="said">
            <span
              >{summary.words}{#each summary.removed.slice(0, 2) as l, j (j)}{' · '}<del>{l}</del>{/each}{#each summary.added.slice(0, 2) as l, j (j)}{' · '}<ins>{l}</ins>{/each}</span
            >
            <span class="acts">
              {#if edited.has(arg)}<button type="button" class="lnk" onclick={() => onundo(arg)}>Undo my edit</button>{/if}
              <button type="button" class="lnk" onclick={ondone}>Done</button>
            </span>
          </div>
        {:else if row.kind === 'text'}
          {#if view === 'changes' && row.before !== null && row.before !== row.after}
            {@const parts = wordDiff(row.before, row.after)}
            <span class="words"
              >{#each parts as p, j (j)}{#if p.kind === 'add'}<ins>{p.text}</ins>{:else if p.kind === 'del'}<del>{p.text}</del>{:else}{p.text}{/if}{/each}</span
            >
          {:else if view === 'changes' && row.before === null}
            <span class="words"><ins>{row.after}</ins></span>
          {:else}
            <span class="words">{row.after}</span>
          {/if}
        {:else if row.kind === 'prose'}
          {#if view === 'source'}
            <pre class="src">{row.afterSource}</pre>
          {:else}
            {@const p = prose(row)}
            {#if p.html === null}
              <pre class="src">{row.afterSource}</pre>
            {:else}
              <article class="md">{@html p.html}</article>
            {/if}
          {/if}
        {:else if row.kind === 'set'}
          <span class="set">
            {#each row.after as v (v)}
              {@const fresh = view === 'changes' && row.before !== null && !row.before.includes(v)}
              <span class="chip solid" class:add={fresh}>{fresh ? '+ ' : ''}{v}</span>
            {/each}
            {#if view === 'changes'}
              {#each (row.before ?? []).filter((v) => !row.after.includes(v)) as v (v)}
                <span class="chip solid gone"><del>{v}</del></span>
              {/each}
            {/if}
          </span>
        {:else if row.kind === 'lines'}
          <div class="lines">
            {#each row.lines as l, j (j)}
              {#if view !== 'result' || l.kind !== 'del'}
                <div class={view === 'result' ? 'same' : l.kind}>{l.text || ' '}</div>
              {/if}
            {/each}
          </div>
        {:else if row.kind === 'markdown'}
          <article class="md">{@html render(row.text)}</article>
        {:else if row.kind === 'kv'}
          <dl class="facts">
            {#each row.rows as r, j (j)}
              <dt>{r.key}</dt>
              <dd class:m={!/\s/.test(r.value)}>{r.value || '—'}</dd>
            {/each}
          </dl>
        {/if}
      </div>
      {#if arg !== null && !open}
        <button type="button" class="lnk edit" {disabled} onclick={() => onedit(arg)}
          ><span aria-hidden="true">✎</span> {edited.has(arg) ? 'edited' : 'edit'}</button
        >
      {:else if open}
        <span class="you" aria-hidden="true">✎ you</span>
      {/if}
    </div>
  {/each}
</div>

<style>
  .rows {
    background: var(--s1);
    border-radius: 6px;
    min-width: 0;
  }
  .row {
    display: grid;
    grid-template-columns: 120px minmax(0, 1fr) auto;
    gap: 6px 14px;
    align-items: baseline;
    padding: 12px 16px;
    min-width: 0;
  }
  .row + .row {
    border-top: 1px solid var(--rule);
  }
  .row.wide {
    grid-template-columns: minmax(0, 1fr) auto;
  }
  .row.editing {
    box-shadow: inset 3px 0 0 var(--acc);
    background: linear-gradient(90deg, var(--wash-run), transparent 40%);
  }
  .name {
    display: grid;
    gap: 2px;
    font: 12px var(--mono);
    color: var(--ink2);
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .name small {
    font: 11px var(--mono);
    color: var(--dim);
  }
  .value {
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: 14px;
    line-height: 1.55;
  }
  .words {
    white-space: pre-wrap;
  }
  ins {
    background: color-mix(in srgb, var(--ok) 22%, transparent);
    text-decoration: underline;
    text-decoration-color: color-mix(in srgb, var(--ok) 60%, transparent);
    text-underline-offset: 3px;
  }
  .words del + ins,
  .words ins + del {
    margin-left: 3px;
  }
  del {
    background: color-mix(in srgb, var(--crit) 18%, transparent);
    color: var(--ink2);
    text-decoration: line-through;
    text-decoration-color: var(--crit);
  }
  .set {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .set .chip.solid {
    font-size: 12px;
    padding: 2px 9px;
    border-radius: 10px;
    background: var(--s2);
  }
  .set .chip.add {
    background: color-mix(in srgb, var(--ok) 20%, var(--s2));
    color: var(--ink);
  }
  .set .chip.gone del {
    background: none;
  }
  .lines {
    font: 12.5px/1.55 var(--mono);
  }
  .lines div {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    padding: 0 6px;
    border-radius: 2px;
  }
  .lines .add {
    background: color-mix(in srgb, var(--ok) 16%, transparent);
  }
  .lines .add::before {
    content: '+ ';
    color: var(--ok);
  }
  .lines .del {
    background: color-mix(in srgb, var(--crit) 14%, transparent);
    color: var(--ink2);
  }
  .lines .del::before {
    content: '− ';
    color: var(--crit);
  }
  .lines .head {
    color: var(--dim);
    margin-top: 4px;
  }
  .src {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font: 12.5px/1.6 var(--mono);
  }
  .md {
    max-width: 78ch;
    overflow-wrap: anywhere;
  }
  .md :global(:first-child) {
    margin-top: 0;
  }
  .md :global(:last-child) {
    margin-bottom: 0;
  }
  .md :global(h1),
  .md :global(h2),
  .md :global(h3) {
    font-size: 15px;
    font-weight: 600;
    margin: 0.9em 0 0.3em;
  }
  .md :global(p),
  .md :global(ul),
  .md :global(ol) {
    margin: 0 0 0.7em;
  }
  .md :global(pre) {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    background: var(--s2);
    border-radius: 4px;
    padding: 8px 10px;
  }
  .md :global(table) {
    display: block;
    max-width: 100%;
    overflow-x: auto;
    border-collapse: collapse;
    font-size: 13px;
  }
  .md :global(th),
  .md :global(td) {
    border-bottom: 1px solid var(--rule);
    padding: 4px 12px 4px 0;
    text-align: left;
    white-space: nowrap;
  }
  .facts {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: 0 18px;
    margin: 0;
  }
  .facts dt,
  .facts dd {
    padding: 8px 0;
    border-top: 1px solid var(--rule);
  }
  .facts dt:first-of-type,
  .facts dt:first-of-type + dd {
    border-top: 0;
    padding-top: 0;
  }
  .facts dt {
    font: 12px var(--mono);
    color: var(--ink2);
  }
  .facts dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .facts dd.m {
    font: 13px var(--mono);
  }
  .lbl {
    display: block;
    font: 11px var(--mono);
    color: var(--dim);
    margin-bottom: 4px;
  }
  textarea {
    width: 100%;
    box-sizing: border-box;
    background: var(--bg);
    border: 1px solid var(--acc);
    border-radius: 4px;
    color: var(--ink);
    padding: 8px 10px;
    font: 13px/1.6 var(--mono);
  }
  .said {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 4px 14px;
    margin-top: 6px;
    font: 11.5px var(--mono);
    color: var(--ink2);
  }
  .said .acts {
    display: flex;
    gap: 12px;
  }
  .said .lnk,
  .edit {
    font: 12px var(--mono);
  }
  .edit,
  .you {
    color: var(--ink2);
    white-space: nowrap;
  }
  .edit:hover {
    color: var(--acc);
  }
  .you {
    font: 12px var(--mono);
  }
  @media (max-width: 700px) {
    .row,
    .row.wide {
      grid-template-columns: minmax(0, 1fr) auto;
      padding: 10px 12px;
    }
    .name {
      grid-column: 1;
      grid-row: 1;
      display: flex;
      gap: 8px;
      align-items: baseline;
    }
    .edit,
    .you {
      grid-column: 2;
      grid-row: 1;
    }
    .value {
      grid-column: 1 / -1;
    }
  }
</style>
