#!/bin/sh
# Builds the cwTeX Q Bundle Manager packages, one per family plus a small
# shared base, each a texmf tree that the app installs as
# <TeXNova texmf>/<package>/. They are not part of TeXNova.app.
#
#   sh build-cwtexq-package.sh TTF_DIR OUTPUT_DIR
#
# TTF_DIR is the ttf/ folder of cwtex-q-fonts-TTFs v0.42 (all ten TTFs; its
# parent holds copying.txt, license.txt, OFL.txt and README.md).
# Writes OUTPUT_DIR/<package>/ with manifest.json (format 1: package,
# version, depends, files {path: {size, sha256}}) for:
#
#   cwtex-q-base      doc/fonts/cwtex-q-fonts: NOTICE.txt, the upstream README,
#                     the conversion tool and its notes and manifests (the
#                     scripts that are part of the GPL fonts' source) and
#                     copying.txt, license.txt. Depends
#                     on cjk. A few hundred KB.
#   cwtex-q-<family>  family = ming kai hei yuan fangsong. The plain family
#                     cw<family> (alias tn<family>; GPL-2.0-or-later with a font
#                     embedding exception) and the ZH family cw<family>zh
#                     (aliases shenming shenhei shenfs; OFL 1.1): their Type 1
#                     subfonts, TFMs, .fd and .map files, and in
#                     doc/fonts/cwtex-q-<family>: NOTICE.txt, copying.txt,
#                     license.txt, OFL.txt and the plain family's source TTF
#                     (GPL-2 section 3(a)). Depends on cwtex-q-base.
#
# The .fd and .map files go with their fonts: the Gen-2 worker takes a family
# as installed when c70<family>.fd is present, and reads every .map file, so
# a package's map lists only the fonts that package carries.
# The tool's .afm files are left out: TeX never reads them.
# Python runs only here, offline; TeXNova itself never runs it.
set -eu

[ $# -eq 2 ] || { echo "usage: sh build-cwtexq-package.sh TTF_DIR OUTPUT_DIR" >&2; exit 2; }
ttf=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
tool=${CWTEXQ_TOOL:-$here/../../novatex-core/tools/cwtexq-type1.py}
notes=${CWTEXQ_NOTES:-$here/../../novatex-core/tools/cwtexq-fonts.md}
upstream=$(dirname "$ttf")

for file in copying.txt license.txt OFL.txt README.md; do
    [ -f "$upstream/$file" ] || { echo "missing $upstream/$file" >&2; exit 1; }
done

stage=$(mktemp -d "${TMPDIR:-/tmp}/cwtexq-package.XXXXXX")
trap 'rm -rf "$stage"' EXIT
# The tool checks every TTF against v0.42's SHA-256 and stops on any other.
python3 -I "$tool" "$stage/plain" --ttf-dir "$ttf"
python3 -I "$tool" "$stage/zh" --ttf-dir "$ttf" --zh

python3 -I - "$stage" "$ttf" "$upstream" "$tool" "$notes" "$out" <<'PY'
import glob, hashlib, json, os, shutil, sys

stage, ttf, upstream, tool, notes, out = sys.argv[1:7]
VERSION = "0.42-2"
SOURCE = "https://github.com/l10n-tw/cwtex-q-fonts-TTFs/releases/tag/v0.42"
FAMILIES = {  # family: (plain TTF stem, ZH TTF stem, title, ZH aliases)
    "ming": ("cwTeXQMing-Medium", "cwTeXQMingZH-Medium", "明體", ["shenming"]),
    "kai": ("cwTeXQKai-Medium", "cwTeXQKaiZH-Medium", "楷書", []),
    "hei": ("cwTeXQHei-Bold", "cwTeXQHeiZH-Bold", "黑體", ["shenhei"]),
    "yuan": ("cwTeXQYuan-Medium", "cwTeXQYuanZH-Medium", "圓體", []),
    "fangsong": ("cwTeXQFangsong-Medium", "cwTeXQFangsongZH-Medium", "仿宋", ["shenfs"]),
}

def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()

def copy(source, package, path):
    target = os.path.join(out, package, path)
    os.makedirs(os.path.dirname(target), exist_ok=True)
    shutil.copyfile(source, target)

def write(package, path, text):
    target = os.path.join(out, package, path)
    os.makedirs(os.path.dirname(target), exist_ok=True)
    with open(target, "w", encoding="utf-8") as handle:
        handle.write(text)

def manifest(package, depends):
    root = os.path.join(out, package)
    files = {}
    for directory, _, names in os.walk(root):
        for name in names:
            full = os.path.join(directory, name)
            path = os.path.relpath(full, root).replace(os.sep, "/")
            if path != "manifest.json":
                files[path] = {"size": os.path.getsize(full), "sha256": sha256(full)}
    with open(os.path.join(root, "manifest.json"), "w", encoding="utf-8") as handle:
        json.dump({"format": 1, "package": package, "version": VERSION, "depends": depends, "files": files},
                  handle, indent=1, sort_keys=True)
    size = sum(record["size"] for record in files.values())
    print(f"{package} {VERSION}: {len(files)} files, {size} bytes")

def drop_seconds(value):
    if isinstance(value, dict):
        return {key: drop_seconds(item) for key, item in value.items() if key != "seconds"}
    return [drop_seconds(item) for item in value] if isinstance(value, list) else value

# cwtex-q-base: what every family shares.
base = "cwtex-q-base"
shutil.rmtree(os.path.join(out, base), ignore_errors=True)
doc = "doc/fonts/cwtex-q-fonts"
copy(os.path.join(upstream, "README.md"), base, f"{doc}/README-upstream.md")
for name in ("copying.txt", "license.txt"):
    copy(os.path.join(upstream, name), base, f"{doc}/{name}")
copy(tool, base, f"{doc}/tool/cwtexq-type1.py")
copy(notes, base, f"{doc}/tool/cwtexq-fonts.md")
for build in ("plain", "zh"):
    # The tool's manifest, less its timings: the same fonts give the same archive.
    with open(os.path.join(stage, build, "cwtexq-manifest.json"), encoding="utf-8") as handle:
        data = drop_seconds(json.load(handle))
    write(base, f"{doc}/tool/cwtexq-manifest-{build}.json", json.dumps(data, indent=1, sort_keys=True, ensure_ascii=False) + "\n")
write(base, f"{doc}/NOTICE.txt", f"""cwtex-q-base {VERSION}: shared files of the TeXNova cwTeX Q packages
=====================================================================

The fonts are in one package per family: cwtex-q-ming, cwtex-q-kai,
cwtex-q-hei, cwtex-q-yuan and cwtex-q-fangsong; each depends on this one,
and this one on cjk (CJK.sty, CJKutf8.sty).

tool/cwtexq-type1.py (TeXNova; Python 3, standard library only) made every
font in them from cwTeX Q v0.42, {SOURCE}:
each TTF is split into one Type 1 font per Unicode plane (U+hh00-hhFF) with
a TFM. Quadratic outlines are raised to cubic ones, coordinates scaled from
1024 to 1000 units per em and rounded; no glyph is added or changed. The .fd
and .map files are generated by the same tool. tool/cwtexq-manifest-*.json
record each family's planes, glyph counts and file sizes.
The tool and its notes are part of the GPL families' corresponding source
(the scripts that control the conversion); each family package carries its
source TTF and the license texts; copying.txt and license.txt (the GPL)
are here too.

README-upstream.md is cwTeX Q's own README.
""")
manifest(base, ["cjk"])

for family, (plain, zh, title, shen) in FAMILIES.items():
    package = f"cwtex-q-{family}"
    shutil.rmtree(os.path.join(out, package), ignore_errors=True)
    names = [f"cw{family}", f"cw{family}zh"]
    aliases = [f"tn{family}"] + shen
    for build, stem in (("plain", f"cw{family}"), ("zh", f"cw{family}zh")):
        directory = os.path.join(stage, build)
        fonts = sorted(glob.glob(os.path.join(directory, f"{stem}u[0-9a-f][0-9a-f].pfb")))
        assert fonts, (build, stem)
        for pfb in fonts:
            name = os.path.basename(pfb)[:-4]
            copy(pfb, package, f"fonts/type1/cwtex-q-fonts/{name}.pfb")
            copy(os.path.join(directory, name + ".tfm"), package, f"fonts/tfm/cwtex-q-fonts/{name}.tfm")
        copy(os.path.join(directory, f"{stem}.map"), package, f"fonts/map/pdftex/cwtex-q-fonts/{stem}.map")
    for fd_family in names + aliases:
        for build in ("plain", "zh"):
            fd = os.path.join(stage, build, f"c70{fd_family}.fd")
            if os.path.exists(fd):
                copy(fd, package, f"tex/latex/cwtex-q-fonts/c70{fd_family}.fd")
                break
        else:
            raise SystemExit(f"no c70{fd_family}.fd")
    doc = f"doc/fonts/{package}"
    for name in ("copying.txt", "license.txt", "OFL.txt"):
        copy(os.path.join(upstream, name), package, f"{doc}/{name}")
    copy(os.path.join(ttf, plain + ".ttf"), package, f"{doc}/source/{plain}.ttf")
    write(package, f"{doc}/NOTICE.txt", f"""{package} {VERSION}: cwTeX Q {title} for CJKutf8 under pdfLaTeX and NovaTeX Gen-2
================================================================================

Families
  cw{family} (alias tn{family}): converted from {plain}.ttf.
    GPL version 2 or later, with the font embedding exception in copying.txt
    (license.txt is the GPL text). Documents that embed these fonts are not
    thereby covered by the GPL. copying.txt reserves the upstream font names.
  cw{family}zh{"" if not shen else " (alias " + ", ".join(shen) + ")"}: converted from {zh}.ttf.
    SIL Open Font License 1.1 (OFL.txt). The converted fonts are named
    cw{family}zhu<plane> and use none of OFL.txt's Reserved Font Names.

  cwTeX Q v0.42, {SOURCE}
  Copyright: Tsong-Min Wu, Tsong-Huey Wu, Edward G.J. Lee and Chen-Pan Liao;
  each converted font program's /Notice names its source TTF.

Source (GPL-2 section 3(a))
  source/{plain}.ttf  SHA-256 {sha256(os.path.join(ttf, plain + ".ttf"))}
  The conversion tool is in cwtex-q-base (doc/fonts/cwtex-q-fonts/tool):
    python3 -I cwtexq-type1.py OUT --ttf-dir source
  (the ZH family: --zh, with {zh}.ttf from the release above).

Requires
  cwtex-q-base and, through it, cjk.
""")
    manifest(package, [base])
PY
