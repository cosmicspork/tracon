#!/usr/bin/env bash
# Rebuilds fonts/ from upstream releases. The outputs are committed; run this
# only to change a family, a weight or the glyphs kept.
#
#   scripts/subset-fonts.sh <dir with MonaspiceNeNerdFontMono-*.otf> <dir with the
#       @fontsource-variable/atkinson-hyperlegible-next package's files/>
#
# Monaspice Ne is Monaspace Neon as Nerd Fonts patches it (Monaspace.zip from
# https://github.com/ryanoasis/nerd-fonts/releases). The whole face is about
# 1.5 MB a weight as woff2, nearly all of it icon glyphs the interface does not
# draw, so only these are kept: Latin and Latin-1, punctuation, arrows, maths,
# box drawing, blocks and shapes, and the icons the interface draws (the
# session transcript's, named in spa/src/lib/icons.ts). Add an icon's
# codepoint to `icons` before drawing it.
#
# Atkinson Hyperlegible Next ships as a variable face already cut to Latin, so
# its two files are copied as they are.
set -euo pipefail

mono="${1:?the directory holding MonaspiceNeNerdFontMono-*.otf}"
sans="${2:?the directory holding atkinson-hyperlegible-next-latin-wght-*.woff2}"
out="$(cd "$(dirname "$0")/.." && pwd)/fonts"

keep="U+0020-007E,U+00A0-00FF,U+2010-2027,U+2030-205E,U+20AC,U+2122"
keep+=",U+2190-21FF,U+2200-22FF,U+2500-259F,U+25A0-25FF,U+2713-2717"
# Codicons (cod-*) and one Octicon (oct-hourglass), as spa/src/lib/icons.ts maps them.
icons="EA61,EA62,EA64,EA67,EA6B,EA6C,EA6D,EA70,EA71,EA73,EA76,EA77,EA79,EA7A,EA7B,EA7C"
icons+=",EA7F,EA80,EA82,EA84,EA85,EA87,EAB2,EAB3,EAB4,EAB6,EABC,EACD,EAFC,EAFE,EB01"
icons+=",EB03,EB29,EB2D,EB34,EB50,EB53,EBA4,EBA5,EBD5,EC0F,EC10,EC20,EC6F,F4E3"
keep+=",U+${icons//,/,U+}"

for style in Regular Italic Bold; do
  uvx --from 'fonttools[woff]' pyftsubset \
    "$mono/MonaspiceNeNerdFontMono-$style.otf" \
    --unicodes="$keep" --flavor=woff2 \
    --output-file="$out/MonaspiceNeNerdFontMono-$style.woff2"
done

cp "$sans/atkinson-hyperlegible-next-latin-wght-normal.woff2" "$out/AtkinsonHyperlegibleNext-wght.woff2"
cp "$sans/atkinson-hyperlegible-next-latin-wght-italic.woff2" "$out/AtkinsonHyperlegibleNext-Italic-wght.woff2"
