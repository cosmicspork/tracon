# @tracon/ui

Tracon's design tokens, base styles and theme bridge. The Tracon interface is
built on them, and so can a plugin page, so that it looks and themes like the
rest of the interface. Plain CSS and small TypeScript modules with no framework
dependency, plus optional Svelte 5 components built on them.

## Install

The package's version is Tracon's. Each release publishes it to npm as
`@cosmicspork/tracon-ui` (the `@tracon` scope on npm belongs to another project).
Install it under its own name, so imports read `@tracon/ui`:

```sh
bun add @tracon/ui@npm:@cosmicspork/tracon-ui
```

The release also attaches the same build as `tracon-ui-<version>.tgz`:

```sh
bun add https://github.com/cosmicspork/tracon/releases/download/v<version>/tracon-ui-<version>.tgz
```

## Use

```ts
// main.ts
import '@tracon/ui/index.css' // fonts.css, tokens.css, then base.css
import { connectChrome, connectTheme } from '@tracon/ui'

connectTheme()
connectChrome() // only once nothing sits in a bottom corner (see below)
```

- `fonts.css`: the faces `--sans` and `--mono` name, as files in `fonts/`: Atkinson
  Hyperlegible Next (variable, weights 200 to 800, with italic) and Monaspice Ne
  (Monaspace Neon as Nerd Fonts patches it; regular, italic and bold, cut to Latin,
  arrows, box drawing and the icons the interface draws), plus Tracon Icons, the icons alone
  from Monaspice's file, which `--sans` falls back to for an icon in a sentence. `index.css` imports it, and a bundler
  copies the files beside your page's other assets, so nothing is fetched from another
  origin. `scripts/subset-fonts.sh` rebuilds them.
- `tokens.css`: the custom properties (`--bg`, `--s1`..`--s4`, `--ink`, `--ink2`,
  `--dim`, `--rule`, `--acc`, `--acc-ink`, `--seg-on`, `--seg-bad`, `--wait`, `--crit`, `--ok`, the
  `--wash-*` and `--sans` / `--mono`). Dark by default; light follows the system
  unless `:root[data-theme]` says otherwise.
- `base.css`: the reset and shared primitives (`.btn`, `.lnk`, `.banner`,
  `.empty`, `.note`, `.segmented`, `.toggle`, `.chip`, `.tag`, `kbd`, ...), a
  row's state as a 3px bar plus a wash (`.tone-wait`, `.tone-run`, `.tone-ok`,
  `.tone-crit`, `.tone-dim`, `.tone-none`; `.tone-flat` for the wash alone), and
  `.gutter`, the grid rows line up on (`--gutter-lead` | `--gutter-icon` |
  content | side). Also:
  - `.chip.solid`: a filled chip for a count or a fact (mono 11px on `--s2`, 4px
    radius, no status dot), with an optional leading icon span and `.ok` / `.crit`
    text, on the chip or on one part of it;
  - `.meter-bar`: a share of a budget, `<span class="meter-bar" style="--meter-fill:
    40%"><i></i></span>`, 64px long unless `--meter-width` says otherwise;
  - `.popover`: a floating surface, `--popover-bg` with `--popover-shadow` (both
    in `tokens.css`, for either theme) and an 8px radius;
  - `.spin` and `@keyframes spin`: something still working (`--spin-duration`);
  - `.ph` (`.ph-box`, `.ph-row`, `.ph-lines`, `.ph-chips`, `.ph-card`, `.ph-what`,
    `.ph-ring`): a screen's shape while it loads, flat boxes that pulse slowly,
    hidden for its first 150ms; `Placeholder` draws it;
  - `.banner.info`, and a banner with an icon: a status line (a `.gi` child, then
    `.txt` with an optional `<strong>` lead, `.act` and `.more`);
  - `kbd.outline`, a key named in passing, and `.segmented.compact`, the small
    mono choice (on a `.card` or under `.on-s1` its track steps up to `--s2`);
  - `.qrow` (with `.qrow-meta`): Home's queue row, `class="qrow gutter
    tone-<state>"` with `.age`, `.gi`, the content (`.ti`, `.qrow-meta`) and
    `.side`; an `<a class="qrow">` is one link and lightens on hover;
  - `.slots`: a decision row's answers in three fixed-width `.slot`s on the
    right (open, no, yes), so the yes answer lines up down a list, and `.extra`
    under them;
  - `.phead`, `.toolbar` and `.crumb`: a page's head, its filter line and the
    way back; `a.btn` has no underline;
  - `.input`, `.select` (with `.mono`), `.field`, `.fgrid` (`.three`, `.wide`),
    `.pick`, `.ck` and `.lbl-caps`: the controls, one look everywhere; on an
    `--s1` surface (`.on-s1`, or in a `.card`) the fill is `--s2`;
  - `.card` with `.chead` (`b`, `.scope`, `.acts`), `details.card` with a
    `summary.chead` that folds, and `.sub`, a ruled part inside a card;
  - `.kv` (`.two`), `.dt` (`.num`), `.steps` (`.step`, `.si`, `.tx`; `.done`,
    `.now`, `.bad`) and `.codebox`;
  - `.secnav`, the line `SectionNav` draws, with a count (`.n`, `.n.wait`) in a
    segmented option;
  - `.decision-page`: an approval's or an issue draft's page, `.head` (`.bar`,
    the age, `.t`), `.kv`, `.doc` (`.dochead`, `.src`), `.request` and `.decide`.
- `theme`: `applyTheme(theme)`, `connectTheme()` and `THEME_MESSAGE`;
  `connectChrome()`, `CHROME_MESSAGE`, `CHROME_READY` and `MARK_PARAM`;
  `framed` (and `isFramed(win)`), whether the page is inside Tracon's frame.
- `icons`: `ICON`, the glyphs `fonts/` keeps, by name (`ICON.repo`,
  `ICON.failed`, ...), and `CALL_ICON` for the kinds of tool call. Draw one in
  `var(--mono)`. `scripts/subset-fonts.sh` reads the codepoints from `icons.ts`.
- `word-diff`, `load`, `segmented`, `bloom`: the framework-free helpers behind the
  components (`wordDiff` / `wordCounts`, `loadPhase`, `segmentedKey`, and the
  bloom's `petalPlan`, `bloomRadius`, `petalPosition`, `bloomHit`,
  `bloomRelease`).
- `svelte` (needs `svelte` ^5): the interface's own `Row` (with an optional
  `tone`), `SideButton`, `Banner`, `Empty`, `SectionHeader`, `Segmented`,
  `Toggle`, `LoadGate`, `Placeholder`, `WordDiff`, `Bloom`, `Card`, `Help` and `SectionNav`. The interface uses these same
  files, so a plugin page built with them matches it. `Banner` takes an `icon`
  (the status line), the `info` tone and a `more` snippet; `SectionHeader` a
  `variant="pill"` (Home's lanes and the transcript's turns, with `rule`, `hint`
  and `tag`); `Segmented` `compact`, and a `count` (amber with `wait`) on an
  option. `Placeholder` is a screen's shape while it loads (`shape` `list`, with
  `rows`, or `detail`) above one line, "Loading {what}"; `LoadGate` shows it for a
  list. `Card` is a `.card` with its head (`title`, `note`, `scope`,
  `actions`, `tone`; a page sets every card's scope through the `CARD_SCOPE`
  context), `Help` the circled "?" that opens an explanation, and
  `SectionNav` a page's sections as one compact line that scrolls sideways.
- `Bloom` is the phone's navigation: a 56px round mark in the thumb corner
  (`side` `right` or `left`) that fans its `items` (`key`, `label`, `href`,
  `current`, `dot`, `more`) out on a 90° arc. Press, slide toward one and let go,
  or tap the mark to leave the fan open and tap a petal. `onselect` is called with
  the item chosen (the link is followed without it), `icon` draws each petal's
  icon, `dot` puts the amber dot on the mark, and `bind:open` reads or sets
  whether it is open. It sits above `var(--dock, 0px)`, the height of anything
  pinned to the bottom of the viewport.

```svelte
<script lang="ts">
  import { Row, SideButton } from '@tracon/ui/svelte'
</script>

<Row href="/items/1">Item one{#snippet actions()}<SideButton href="/items/1/edit">edit</SideButton>{/snippet}</Row>
```

`connectTheme()` applies the `tracon_theme` query parameter the interface adds to
a plugin frame's URL, then every `{ type: "tracon/theme", theme: "light" | "dark" }`
message posted by the parent window. Anything from another source is ignored.
Opened standalone, it changes nothing and the page follows the system setting.

On a phone the interface's navigation mark floats in a bottom corner, and a
framed page ends above a strip that holds it. `connectChrome()` tells the
interface the page keeps that corner clear, and the page is given the whole
height. It applies the `tracon_mark` query parameter (`left`, `right` or
`none`), then every `{ type: "tracon/chrome", insetBottom, mark }` message from
the parent window, as `--tracon-inset-bottom` and `data-tracon-mark="left|right"`
on the root element, and answers `{ type: "tracon/chrome-ready" }`. Put
`.page-end` on the page's scroll container (and a full-screen dialog's) to pad
its end clear of the mark. Opened standalone it sets nothing, and the variable
falls back to `0px`.

Colour rules: amber (`--wait`) means waiting on the operator and nothing else, red
(`--crit`) is refusal and failure, and state is a 3px bar plus a wash, never an
outline: `tone` on a `Row`, or a `.tone-*` class (`run` for working, `ok` for
done, `dim` for held or gone quiet, `none` for a row with no state among rows
that have one). The wash goes over `--s1` unless the row sets `--tone-ground`.

See docs/guides/plugin-ui.md, "Make your plugin look native", for which
component to use where, and docs/reference/plugins.md, "Looking native".

## Compatibility

Renaming or removing a token, a base class or the theme message is a breaking
change and is listed in Tracon's changelog under `@tracon/ui`. Adding one is not.

## Developing

```sh
bun install && bun test && bun run check
bun run dev    # every component in each state, dark and light, at localhost:5173
just ui-pack   # from the repository root: target/tracon-ui-<version>.tgz
```

## License

MIT (this directory only; see LICENSE here). The rest of Tracon is AGPL-3.0-only.

The fonts in `fonts/` are not MIT: each is under the SIL Open Font License 1.1, in
`fonts/AtkinsonHyperlegibleNext-OFL.txt` and `fonts/Monaspace-OFL.txt`.
