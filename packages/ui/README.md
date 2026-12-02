# @tracon/ui

Tracon's design tokens, base styles and theme bridge. The Tracon interface is
built on them, and so can a plugin page, so that it looks and themes like the
rest of the interface. Plain CSS and small TypeScript modules with no framework
dependency, plus optional Svelte 5 components built on them.

## Install

Each Tracon release attaches `tracon-ui-<version>.tgz`; the package's version is
Tracon's. Install it from the release:

```sh
bun add https://github.com/cosmicspork/tracon/releases/download/v<version>/tracon-ui-<version>.tgz
```

## Use

```ts
// main.ts
import '@tracon/ui/index.css' // fonts.css, tokens.css, then base.css
import { connectTheme } from '@tracon/ui'

connectTheme()
```

- `fonts.css`: the faces `--sans` and `--mono` name, as files in `fonts/`: Atkinson
  Hyperlegible Next (variable, weights 200 to 800, with italic) and Monaspice Ne
  (Monaspace Neon as Nerd Fonts patches it; regular, italic and bold, cut to Latin,
  arrows, box drawing and the icons the interface draws). `index.css` imports it, and a bundler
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
  - `.banner.info`, and a banner with an icon: a status line (a `.gi` child, then
    `.txt` with an optional `<strong>` lead, `.act` and `.more`);
  - `kbd.outline`, a key named in passing, and `.segmented.compact`, the small
    mono choice.
- `theme`: `applyTheme(theme)`, `connectTheme()` and `THEME_MESSAGE`.
- `icons`: `ICON`, the glyphs `fonts/` keeps, by name (`ICON.repo`,
  `ICON.failed`, ...), and `CALL_ICON` for the kinds of tool call. Draw one in
  `var(--mono)`. `scripts/subset-fonts.sh` reads the codepoints from `icons.ts`.
- `word-diff`, `load`, `segmented`: the framework-free helpers behind the
  components (`wordDiff` / `wordCounts`, `loadPhase`, `segmentedKey`).
- `svelte` (needs `svelte` ^5): the interface's own `Row` (with an optional
  `tone`), `SideButton`,
  `Banner`, `Empty`, `SectionHeader`, `Segmented`, `Toggle`, `LoadGate` and
  `WordDiff`. The interface uses these same files, so a plugin page built with
  them matches it. `Banner` takes an `icon` (the status line), the `info` tone
  and a `more` snippet; `SectionHeader` a `variant="pill"` (Home's lanes and the
  transcript's turns, with `rule`, `hint` and `tag`); `Segmented` `compact`.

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
