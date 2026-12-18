#!/bin/sh
# Install the cwTeX Q CJKutf8 fonts (cwming cwkai cwhei cwyuan cwfs; cwfangsong = cwfs)
# into MacTeX's texmf-local. Run:  sudo sh install-cwtex.sh
set -eu
PATH=/Library/TeX/texbin:$PATH
HERE=$(cd "$(dirname "$0")" && pwd)
SRC="$HERE/texmf"
DST=/usr/local/texlive/texmf-local
[ "$(id -u)" = 0 ] || { echo "Run with sudo: sudo sh $0" >&2; exit 1; }
[ -f "$SRC/fonts/map/pdftex/cwtexq-cjk/cwtexq-cjk.map" ] || { echo "Missing $SRC" >&2; exit 1; }
for d in fonts/type1/cwtexq-cjk fonts/tfm/cwtexq-cjk fonts/map/pdftex/cwtexq-cjk tex/latex/cwtexq-cjk doc/fonts/cwtexq-cjk; do
  mkdir -p "$DST/$d"
  cp -R "$SRC/$d/." "$DST/$d/"
done
mktexlsr "$DST"
CFG="$DST/web2c/updmap.cfg"   # texmf-local: survives yearly MacTeX upgrades
grep -q '^Map cwtexq-cjk.map' "$CFG" 2>/dev/null || printf '\n# cwTeX Q CJKutf8\nMap cwtexq-cjk.map\n' >> "$CFG"
updmap-sys
echo "Done. Test: pdflatex with \\begin{CJK}{UTF8}{cwming} ... \\end{CJK}"
