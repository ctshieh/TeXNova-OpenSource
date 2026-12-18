#!/bin/sh
# Replaces novatex-pdf/ with the backend crate at COMMIT of the private
# TeXNova repository, then runs check-public.sh on it. An export that still
# names internal references stops here: reword them (comments and docs
# only; behaviour stays) and run tools/check-public.sh novatex-pdf again
# before committing.
#
#   sh tools/export-novatex-pdf.sh PRIVATE_REPO COMMIT
set -eu
[ "$#" -eq 2 ] || { echo "usage: sh tools/export-novatex-pdf.sh PRIVATE_REPO COMMIT" >&2; exit 2; }
here=$(cd "$(dirname "$0")/.." && pwd)
commit=$(git -C "$1" rev-parse --verify "$2^{commit}")
rm -rf "$here/novatex-pdf"
mkdir "$here/novatex-pdf"
git -C "$1" archive --format=tar "${commit}:source/research/novatex-pdf-backend" | tar -x -C "$here/novatex-pdf"
echo "novatex-pdf/: exported from commit $commit"
sh "$here/tools/check-public.sh" "$here/novatex-pdf"
