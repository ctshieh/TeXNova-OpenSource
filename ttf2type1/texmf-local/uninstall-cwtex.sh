#!/bin/sh
# Remove what install-cwtex.sh added. Run:  sudo sh uninstall-cwtex.sh
set -eu
PATH=/Library/TeX/texbin:$PATH
DST=/usr/local/texlive/texmf-local
[ "$(id -u)" = 0 ] || { echo "Run with sudo: sudo sh $0" >&2; exit 1; }
updmap-sys --disable cwtexq-cjk.map || true
CFG="$DST/web2c/updmap.cfg"
if [ -f "$CFG" ]; then sed -i '' -e '/^# cwTeX Q CJKutf8$/d' -e '/^Map cwtexq-cjk.map$/d' "$CFG"; fi
for d in fonts/type1/cwtexq-cjk fonts/tfm/cwtexq-cjk fonts/map/pdftex/cwtexq-cjk tex/latex/cwtexq-cjk doc/fonts/cwtexq-cjk; do
  rm -rf "$DST/$d"
done
mktexlsr "$DST"
updmap-sys
echo "cwTeX Q CJK fonts removed."
