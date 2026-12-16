# Make your plugin look native

A plugin page is framed on its own origin, full width under the interface's
navigation (Plugins › your plugin, or its own entry in the rail). It can look,
theme and behave like the rest of Tracon by building on `@tracon/ui`: the tokens,
base styles and theme bridge the interface itself uses, and, for a Svelte page, the
same components. This guide is how. The contract the page lives under (its origin,
the query, what it may call) is in [the plugin reference](../reference/plugins.md#plugin-pages).

## Setup

Each Tracon release publishes the package to npm as `@cosmicspork/tracon-ui`, at
Tracon's version (the `@tracon` scope on npm belongs to another project). Install it
under its own name, so imports read `@tracon/ui`:

```sh
bun add @tracon/ui@npm:@cosmicspork/tracon-ui
```

The release also attaches the same build as `tracon-ui-<version>.tgz`, for a page that
installs from the release instead:

```sh
bun add https://github.com/cosmicspork/tracon/releases/download/v<version>/tracon-ui-<version>.tgz
```

Then, once, before anything renders:

```ts
// main.ts
import '@tracon/ui/index.css' // fonts.css, tokens.css, then base.css
import { connectTheme } from '@tracon/ui'

connectTheme()
```

`connectTheme()` applies the `tracon_theme` the interface puts in the frame's
query, so the first paint is right, then each theme message the interface posts
when the operator changes it. Opened outside Tracon it does nothing.
`connectChrome()`, beside it, gives your page the full height of a phone's
screen; see "Or take the whole height" under Layout before you call it.

A Svelte 5 page can also use the components (Svelte is a peer dependency, so a page
that is not on Svelte keeps the CSS alone):

```svelte
<script lang="ts">
  import { Banner, Empty, LoadGate, Row, SectionHeader, SideButton } from '@tracon/ui/svelte'
</script>
```

| Component | For |
|---|---|
| `Row` | A list line: a link (`href`), a button (`onclick`) or plain (`off`), with a `lead` snippet (a status dot, an icon), its content, and side buttons in `actions`. With no side buttons it takes the whole line. `tone` (`wait`, `run`, `ok`, `crit`, `dim`, `none`) gives it a state's bar and wash. |
| `SideButton` | The quiet button beside a row: dismiss, archive, open on another channel. |
| `Banner` | A line across the page: `tone` `crit` (refusal, failure), `ok`, `info` (news), `dim`, or plain; a bold `detail`; an `action` snippet. With an `icon` it is a status line, as the interface's strip of conditions: the icon in the tone's colour, the text in ink with a `<strong>` lead, the action on the right and `more` under it. |
| `Empty` | Nothing to show, said in words, with an optional `action`; `loading` while it is not known yet. |
| `SectionHeader` | A section's heading with a count or detail in mono, and an `aside` on the right. `variant="pill"` is Home's lane header: a mono pill, the count, a `rule` (`dashed` or `solid`) to the edge, a `hint`, then the `aside`. |
| `Segmented` | A choice of a few, as a radiogroup; arrow keys, Home and End move it. `compact` is the small mono one. An option's `count` follows its label, amber (`wait`) only when what it counts waits on the operator. |
| `SectionNav` | A page's sections as one line under its head: a compact `Segmented` that scrolls sideways rather than wrapping, each section with an optional `count` and `wait`; anything in its children (a `.pick`) sits on the same line. Use it instead of a sidebar of your own when the page is framed. |
| `Card` | A titled group of settings or facts (`.card`): `title`, a `note` shown as help, `scope` (what it applies to; a page can set it for every card inside through the `CARD_SCOPE` context), `actions`, and `tone` for a state's bar and wash. |
| `Help` | A circled "?" beside a label that opens an explanation on click or tap. |
| `Toggle` | A labelled switch with a title and a hint. Several go in a `<div class="toggles">`. |
| `LoadGate` | Loading, failed, or the answer, for a list you fetch (`status: { loaded, error }`). While loading it shows a `Placeholder` (`rows` of them). A refresh that fails after an answer keeps it under the error. |
| `Placeholder` | The shape of what is loading, so the page does not jump when it arrives: `shape` `list` (`rows`, 3 by default) or `detail` (a head, chips and a card), in boxes that pulse slowly, above one line saying "Loading {what}". It stays hidden for its first 150ms, so a fast answer never shows it. |
| `WordDiff` | A text before and after, diffed by word, as an approval card shows a change. |

Some pieces are classes, with no component, so any page can use them:

| Class | For |
|---|---|
| `.chip.solid` | A count or a fact beside a title, as Home's rows count files and lines; a leading icon span, `.ok` / `.crit` text. |
| `.meter-bar` | A share of a budget: `<span class="meter-bar" style="--meter-fill: 40%"><i></i></span>`. |
| `.popover` | A menu, a picker or a help panel: the floating surface, themed by `--popover-bg` and `--popover-shadow`. |
| `.spin` | Something still working: a glyph or a ring that turns. |
| `kbd.outline` | A key named in passing, as a hint beside a control. |
| `.qrow` | Home's queue row: `class="qrow gutter tone-<state>"` with `.age`, `.gi` (the icon), the content (`.ti` the title, `.qrow-meta` the facts under it) and `.side`. An `<a class="qrow">` is a row that is one link. |
| `.slots` | A decision row's answers in three fixed-width places on the right (open, no, yes), each a `.slot`, so the yes answer lines up down a list; other answers go in `.extra` under them. |
| `.phead`, `.toolbar`, `.crumb` | A page's head (an `.h4` title and its actions; `.grow` takes the free width), the line of filters under it, and the way back above the title. |
| `.input`, `.select`, `.field`, `.fgrid`, `.pick`, `.ck` | A text box and a select (`.mono` for code), a labelled control (a first `span` as the label, a `small` hint), fields on a two-column grid (`.three` for three, `.wide` spans it; one column on a phone), a select that reads as a segment of a `.toolbar`, and a themed checkbox. On an `--s1` surface (`.on-s1`, or inside a `.card`) the fill steps up to `--s2`. |
| `.card`, `.chead`, `.sub` | A titled group: `.chead` holds the title (`b`), `.scope` and `.acts`; a `<details class="card">` with a `<summary class="chead">` folds; `.sub` is a ruled part inside it. |
| `.kv`, `.dt` | Facts as label and value pairs (`<dl class="kv">`, `.two` for two pairs a line), and a data table (`<table class="dt">`, `.num` right-aligns a figure). |
| `.steps`, `.codebox` | A numbered list of steps (`.step` with `.si` and `.tx`; `.done`, `.now`, `.bad`), and a code to compare, large and centred. |
| `.decision-page` | A page that asks the operator to decide, as an approval's: `.head` (`.bar`, the age, `.t`), `.kv`, `.doc` with a `.dochead` and `.src`, `.request` folded, and the `.decide` bar. |

Whether the page is inside Tracon's frame is `framed` (or `isFramed()`) from
`@tracon/ui`: a framed page leaves navigation to the interface.

To draw one of the interface's icons, import `ICON` from `@tracon/ui/icons` and put
the glyph in `var(--mono)`: `<span style="font-family: var(--mono)">{ICON.repo}</span>`.
The package's font keeps exactly those glyphs.

Run `bun run dev` in `packages/ui` of the Tracon repository to see each of them, in
either scheme. A component joins the package only once a second page needs it, and
anything that reads the node's API stays in the interface.

## Layout

- **The page owns the whole frame.** There is no margin around it: give your page
  its own padding (the interface uses 16px on a phone, 24px or so on a desktop).
- **Don't repeat what the interface already says.** The tab title and the
  navigation name the plugin, and the channel it was opened on is in its address;
  a heading that says "Workboard · personal" again only pushes the content down.
- **Leave the phone's navigation mark to the interface.** On a phone the
  interface's navigation is a round mark in a bottom corner of the screen (the
  right one unless the operator chose left). Until your page calls
  `connectChrome()`, its frame ends 82px above the bottom of the screen, over a
  strip that holds the mark, so nothing of yours needs to reserve space for it
  or draw over it.
- **Or take the whole height.** Call `connectChrome()` beside `connectTheme()`
  and the interface drops the strip: your page fills the screen and the mark
  floats over its bottom corner. Do this only once nothing of yours is pinned
  in either bottom corner (a floating button, a save bar's end, a toast), and
  nothing that comes last in a scroll can end up under the mark: the operator
  can put it on either side. Put `.page-end` on your scroll container (and on a
  full-screen dialog's) so its last line scrolls clear of the mark; it pads by
  `--tracon-inset-bottom`, which is 0 at desktop width and outside Tracon. To
  place a bar of your own, read `data-tracon-mark` (`left` or `right`, absent
  with no mark) on the root element.
- **One column on a phone.** At 700px and below the interface stacks; a table
  that cannot fit becomes rows.

## Colour and state

- **Amber (`--wait`) means waiting on the operator, and nothing else.** Not
  "warning", not "in progress".
- **Red (`--crit`) is refusal and failure.** A thing that could not be done, or
  was not allowed.
- **State is a 3px bar plus a wash, never an outline or a border.** Put it on a
  row with `Row`'s `tone`, or on any element with a `.tone-*` class from
  `base.css`; don't draw the bar and the wash yourself:

  | Tone | When |
  |---|---|
  | `wait` | Waiting on the operator, and only that (amber). |
  | `run` | Working, or ready to work (the accent). |
  | `ok` | Done, landed, healthy. |
  | `crit` | Refused or failed (red), and only that. |
  | `dim` | Held, paused, gone quiet, unreachable. |
  | `none` | No state, in a list of rows that have one: a grey bar, no wash. |

  The wash goes over `--s1`; a row on another surface sets `--tone-ground`
  (`--s2`, say). Each class sets `--tone` (the bar's colour) and `--tone-wash`, so
  a part that carries the row's bar on, such as a log under it, can read them, and
  a row that wants the bar without the wash sets `--tone-wash: transparent`.
  `.tone-flat` with a tone is the wash alone, flat and with no bar, for a line
  inside a log.
- **Rows that line up share a gutter.** `.gutter` is the grid the interface's
  queue and transcript rows use: lead (an age or a time) | icon | content |
  side, the first two as wide as `--gutter-lead` and `--gutter-icon` (52px and
  22px unless set).
- **Surfaces step up by `--s1`, `--s2`, `--s3`,** not by borders. A row is `--s1`
  on the page's `--bg`, and `--s2` under the pointer.

## Type

- `--sans` for prose: titles, labels, sentences. It is Atkinson Hyperlegible Next, in
  any weight from 200 to 800, and draws an `ICON` in a sentence from the mono face's
  icons.
- `--mono` is Monaspice Ne (Monaspace Neon with the powerline glyphs), in regular,
  italic and bold. Both faces ship in the package and `index.css` loads them, so your
  page fetches them from its own origin and needs no font of its own.
- `--mono` for what a person might copy or compare: ids, versions, counts, dates,
  paths, branch names. A row's second line is usually mono.

## Controls

- `.btn.p` for the one primary action on a screen, and only one.
- `.btn.d` only for what cannot be taken back (delete, discard).
- `.lnk` for an inline action in a sentence or a row.
- Confirm in the page, never with `confirm()`: a dialog from a framed origin is
  blocked or easy to mistake for the interface's own. Show the consequence inline
  with the action that commits it.
- A copy button may call `navigator.clipboard.writeText` on the click: the frame
  delegates writing the clipboard. Reading it is not delegated, so don't offer a
  paste button; let the operator paste into a field.

## Standalone development

Serve the page with your own dev server while you work. Outside Tracon
`connectTheme()` changes nothing, so the page follows the system scheme; switch
your system (or the browser's emulation) to see both. Anything that needs the
node, such as tool calls through the page's bridge, has to be stubbed there.

## Do and don't

A workboard-style list, before:

```svelte
<h2>Workboard — personal</h2>
<ul>
  {#each items as item}
    <li style="border: 1px solid orange">
      <a href={item.url}>{item.title}</a> ({item.state})
      <button onclick={() => remove(item)}>Delete</button>
    </li>
  {/each}
</ul>
```

After: no repeated title, rows with a state bar and a mono second line, a quiet
side button, and the loading and empty states said:

```svelte
<script lang="ts">
  import { Empty, LoadGate, Row, SideButton } from '@tracon/ui/svelte'
</script>

<LoadGate {status} what="the board">
  {#each items as item (item.id)}
    <Row href={item.url} tone={item.waiting ? 'wait' : 'none'}>
      <span class="t">{item.title}<small>{item.key} · {item.state}</small></span>
      {#snippet actions()}<SideButton onclick={() => archive(item)}>archive</SideButton>{/snippet}
    </Row>
  {:else}
    <Empty>Nothing on the board.</Empty>
  {/each}
</LoadGate>

<style>
  .t { display: grid; gap: 2px; min-width: 0; }
  .t small { font: 12px var(--mono); color: var(--dim); }
</style>
```
