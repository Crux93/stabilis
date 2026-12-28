#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Runs the installer for real on a throwaway CI machine, in Git Bash and without windows: twice,
# and while a program called Resolve.exe runs. Runs the installed plugin outside Resolve,
# removes it and checks that nothing is left.
#   packaging/windows/test/install_test.sh INSTALLER HARNESS CLIP
set -euo pipefail

[[ "${GITHUB_ACTIONS:-}" == true ]] || { echo "This changes Program Files: run it only on a GitHub Actions machine." >&2; exit 2; }
installer="$1"
harness="$2"
clip="$3"
root="$(cd "$(dirname "$0")/../../.." && pwd)"
stage="$root/build/windows/stage"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
plugins="/c/Program Files/Common Files/OFX/Plugins"
resolve="/c/ProgramData/Blackmagic Design/DaVinci Resolve"
bundle="$plugins/Stabilis.ofx.bundle"
scripts="$resolve/Fusion/Scripts/Edit"
integration="$resolve/Support/Workflow Integration Plugins/io.github.hocide.stabilis"
program="/c/Program Files/Stabilis"
key='HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\io.github.hocide.stabilis_is1'
notes="$(cygpath -u "$LOCALAPPDATA")/Stabilis"
work="$(mktemp -d)"

fail() {
    echo "FAIL: $*" >&2
    if [[ -f $work/log.txt ]]; then cat "$work/log.txt" >&2; fi
    exit 1
}
with_options() { MSYS2_ARG_CONV_EXCL='*' "$@"; }  # Git Bash would take the options for paths
silently() {  # runs the installer or the uninstaller
    rm -f "$work/log.txt"
    with_options "$1" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART "/LOG=$(cygpath -w "$work/log.txt")"
}
registered() { with_options reg query "$key" /v "$1" | tr -d '\r' | sed -n "s/^ *$1 *REG_SZ *//p"; }
start_resolve() {
    "$work/Resolve.exe" -n 600 127.0.0.1 > /dev/null &
    sleep 3
}
quit_resolve() {  # fails if the installer has closed it
    with_options taskkill /F /IM Resolve.exe || fail "Resolve.exe did not run any more"
    sleep 1
}

# Files of others, which have to stay
mkdir -p "$plugins/Other.ofx.bundle" "$scripts" "$notes"
echo other > "$scripts/Other.py"
echo '{}' > "$notes/ranges.json"
cp /c/Windows/System32/ping.exe "$work/Resolve.exe"  # any program that keeps running

echo "== Resolve is running"
start_resolve
code=0
silently "$installer" || code=$?
[[ $code == 7 ]] || fail "expected code 7 (cannot proceed) while Resolve is running, not $code"
[[ ! -e $bundle && ! -e $program ]] || fail "installed something while Resolve was running"
quit_resolve

for run in "first installation" "installation over it"; do
    echo "== $run"
    silently "$installer" || fail "the installer returned $?"
    diff -r "$stage/Stabilis.ofx.bundle" "$bundle"
    diff -r "$stage/integration" "$integration"
    for file in "$stage/scripts/"*; do cmp "$file" "$scripts/$(basename "$file")"; done
    # Files of the previous version, which must not survive the second run and the removal
    touch "$bundle/Contents/Resources/leftover" "$integration/leftover"
done

echo "== Windows' list of apps"
[[ "$(registered DisplayName)" == Stabilis ]] || fail "name: $(registered DisplayName)"
[[ "$(registered DisplayVersion)" == "$version" ]] || fail "version: $(registered DisplayVersion)"
[[ -f "$(cygpath -u "$(registered DisplayIcon)")" ]] || fail "icon: $(registered DisplayIcon)"
reg query "$key"

echo "== the installed plugin"
HARNESS_MUST_STABILIZE=1 "$harness" "$bundle/Contents/Win64/Stabilis.ofx" "$clip" 30

echo "== removal while Resolve is running"
start_resolve
if silently "$program/unins000.exe"; then fail "went on while Resolve was running"; fi
[[ -f $bundle/Contents/Win64/Stabilis.ofx ]] || fail "removed something while Resolve was running"
quit_resolve

echo "== removal"
silently "$program/unins000.exe" || fail "the uninstaller returned $?"
for ((i = 0; i < 30; ++i)); do  # a copy of the uninstaller deletes the last file a little later
    [[ -e $program ]] || break
    sleep 1
done
for left in "$bundle" "$integration" "$program" "$scripts/Stabilis"*; do
    [[ ! -e $left ]] || fail "still there: $left"
done
if reg query "$key" 2> /dev/null; then fail "still in Windows' list of apps"; fi
[[ -d $plugins/Other.ofx.bundle && -f $scripts/Other.py && -f $notes/ranges.json ]] || fail "files of others are gone"
echo "PASS"
