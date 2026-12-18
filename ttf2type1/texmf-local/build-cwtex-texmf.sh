#!/bin/sh
# Builds a texmf tree of the five cwTeX Q families for CJKutf8 with pdfLaTeX,
# ready for install-cwtex.sh (MacTeX / TeX Live texmf-local).
#
#   sh build-cwtex-texmf.sh TTF_DIR
#
# TTF_DIR is the ttf/ folder of cwtex-q-fonts-TTFs v0.42. Writes ./texmf next
# to this script:
#   fonts/type1/cwtexq-cjk/  Type 1 subfonts <family>u<hh>.pfb (ttf2type1.py)
#   fonts/tfm/cwtexq-cjk/    their TFMs
#   fonts/map/pdftex/cwtexq-cjk/cwtexq-cjk.map   one map for all five
#   tex/latex/cwtexq-cjk/    c70<family>.fd: cwming cwkai cwhei cwyuan
#                            cwfangsong, and cwfs (= cwfangsong). Italic,
#                            slanted, small caps and the b/sb/l series fall
#                            back to the upright/bold shapes instead of
#                            CJK's default "song" (Cyberbit)
#   doc/fonts/cwtexq-cjk/    the upstream licence files
# The names cwtexq-cjk keep clear of the original cwTeX system (cwtex.map).
set -eu
[ "$#" -eq 1 ] || { echo "usage: sh $0 TTF_DIR" >&2; exit 2; }
ttf=$1
here=$(cd "$(dirname "$0")" && pwd)
tool="$here/../ttf2type1.py"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
python3 -I "$tool" "$work/out" --ttf-dir "$ttf"
T="$here/texmf"
rm -rf "$T"
mkdir -p "$T/fonts/type1/cwtexq-cjk" "$T/fonts/tfm/cwtexq-cjk" "$T/fonts/map/pdftex/cwtexq-cjk" \
    "$T/tex/latex/cwtexq-cjk" "$T/doc/fonts/cwtexq-cjk"
cp "$work"/out/*.pfb "$T/fonts/type1/cwtexq-cjk/"
cp "$work"/out/*.tfm "$T/fonts/tfm/cwtexq-cjk/"
map="$T/fonts/map/pdftex/cwtexq-cjk/cwtexq-cjk.map"
echo "% cwTeX Q Type 1 subfonts for CJKutf8 (ttf2type1.py)" > "$map"
for f in ming kai hei yuan fangsong; do
    grep -v '^%' "$work/out/cw$f.map" >> "$map"
done
# One .fd per family; the map is registered by updmap, so drop \pdfmapfile.
fd() {  # fd FAMILY SUBFONT_PREFIX LABEL
    out="$T/tex/latex/cwtexq-cjk/c70$1.fd"
    bs='\'   # one backslash; printf '%s' keeps it (macOS sh's echo would not)
    {
        printf '%s\n' "% CJKutf8 font definition for $3: the cwTeX Q Type 1 subfonts $2<plane>."
        printf '%s\n' "${bs}ProvidesFile{c70$1.fd}"
        printf '%s\n' "${bs}DeclareFontFamily{C70}{$1}{${bs}hyphenchar ${bs}font${bs}m@ne}"
        printf '%s\n' "${bs}DeclareFontShape{C70}{$1}{m}{n}{<-> CJK * $2}{${bs}CJKnormal}"
        printf '%s\n' "${bs}DeclareFontShape{C70}{$1}{bx}{n}{<-> CJKb * $2}{${bs}CJKbold}"
        for s in m:m bx:bx b:bx sb:bx l:m; do
            ser=${s%:*}; tgt=${s#*:}
            for sh in n it sl sc; do
                if [ "$sh" = n ] && { [ "$ser" = m ] || [ "$ser" = bx ]; }; then continue; fi
                printf '%s\n' "${bs}DeclareFontShape{C70}{$1}{$ser}{$sh}{<-> ssub * $1/$tgt/n}{}"
            done
        done
        printf '%s\n' "${bs}endinput"
    } > "$out"
}
fd cwming cwmingu "Ming"
fd cwkai cwkaiu "Kai"
fd cwhei cwheiu "Hei"
fd cwyuan cwyuanu "Yuan"
fd cwfangsong cwfangsongu "Fangsong"
fd cwfs cwfangsongu "Fangsong"
for l in copying.txt license.txt README.md; do
    if [ -f "$work/out/$l" ]; then cp "$work/out/$l" "$T/doc/fonts/cwtexq-cjk/"; fi
done
echo "Built $T"
echo "Test before installing:  TEXMFHOME=$T pdflatex test.tex  (with \\pdfmapfile{+cwtexq-cjk.map} in the preamble)"
echo "Install:                 sudo sh $here/install-cwtex.sh"
