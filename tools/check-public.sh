#!/bin/sh
# Fails when the published tree names TeXNova's internal process: change
# request numbers (CR-nnn), the Gen-3 project and its clean-room folders,
# sign-offs, review roles (R1-R5), or a local path. Run it on every export
# into this repository and before every push.
#
#   sh tools/check-public.sh [DIR ...]      (default: the whole repository)
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
[ "$#" -gt 0 ] || set -- "$here"
pattern='CR-[0-9]{3}|NOVATEX_CR[0-9]|gen-?3|cleanroom|signoff|R[1-5] |/Volumes/|/Users/'
# Known false positives: the fake home folder of the test that checks a
# font's path never reaches the PDF (novatex-pdf/src/ntpf_tests.rs).
allowed='secret-home'
# The files git would publish: tracked or new, not ignored (build output
# such as novatex-pdf/target/ is ignored).
found=$(cd "$here" && git ls-files -z --cached --others --exclude-standard -- "$@" \
    | xargs -0 grep -niE "$pattern" -- 2>/dev/null \
    | grep -v -e "^tools/check-public.sh:" -e "$allowed" || true)
if [ -n "$found" ]; then
    printf '%s\n' "$found"
    echo "check-public.sh: internal references above; reword them before publishing" >&2
    exit 1
fi
echo "check-public.sh: no internal references in $*"
