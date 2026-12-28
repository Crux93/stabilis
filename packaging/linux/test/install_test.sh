#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Installs the archive for real on a throwaway CI machine, as root or as a user with sudo, tries
# it while a program with Resolve's command line runs, runs the installed plugin outside Resolve,
# removes it and checks that nothing is left.
#   packaging/linux/test/install_test.sh ARCHIVE HARNESS CLIP
set -euo pipefail

[[ "${GITHUB_ACTIONS:-}" == true ]] || { echo "This changes /usr and /opt: run it only on a GitHub Actions machine." >&2; exit 2; }
archive="$1"
harness="$2"
clip="$3"
bundle="/usr/OFX/Plugins/Stabilis.ofx.bundle"
shared="/opt/resolve/Fusion/Scripts/Edit"
own="$HOME/.local/share/DaVinciResolve/Fusion/Scripts/Edit"
temp="$(mktemp -d)"
work="$temp/un packed"
mkdir "$work"
tar -C "$work" -xzf "$archive"
package="$(echo "$work"/Stabilis-*-Linux)"

as_root() { if ((EUID == 0)); then "$@"; else sudo "$@"; fi; }
fail() { echo "FAIL: $*" >&2; exit 1; }

check() {  # check FOLDER OWNER: everything is in place, and the scripts are only in FOLDER
    diff -r "$package/Stabilis.ofx.bundle" "$bundle"
    diff -r "$package/scripts" "$1"
    [[ -z "$(find "$bundle" ! -user root -o ! -perm -044)" ]] || fail "wrong owner or mode in $bundle"
    [[ -z "$(find "$1" ! -user "$2" -o ! -perm -044)" ]] || { ls -la "$1"; fail "wrong owner or mode in $1"; }
    [[ "$(find "$shared" "$own" -name 'Stabilis*' 2> /dev/null | wc -l)" -eq "$(ls "$package/scripts" | wc -l)" ]] ||
        fail "the scripts are there twice"
}

echo "== Resolve is running"
mkfifo "$temp/wait"  # nobody writes to it, so the program waits until it is stopped
(exec -a /opt/resolve/bin/resolve bash -c 'read -r <> "$1"' bash "$temp/wait") > /dev/null 2>&1 &
sleep 1
if "$package/install.sh"; then fail "went on while Resolve was running"; fi
[[ ! -e $bundle ]] || fail "installed something while Resolve was running"
kill $!
wait $! || true

echo "== first installation, without Resolve"
"$package/install.sh"
check "$own" "$(id -un)"
HARNESS_MUST_STABILIZE=1 "$harness" "$bundle/Contents/Linux-x86-64/Stabilis.ofx" "$clip" 30

echo "== installation over it, with Resolve's folder in /opt"
as_root mkdir -p "$shared"
as_root chmod -R u=rwX,go=rX /opt/resolve  # everybody may write to /opt on GitHub's machines
as_root touch "$bundle/Contents/leftover"  # a file of the earlier version
"$package/install.sh"
check "$shared" root
as_root rm -r /opt/resolve

if ((EUID != 0)); then
    echo "== installation with sudo: the scripts belong to the user"
    sudo "$package/install.sh"
    check "$own" "$(id -un)"
fi

echo "== removal"
"$package/uninstall.sh"
left="$(find /usr/OFX "$own" -name '*tabilis*')"
[[ -z $left ]] || fail "still there: $left"
echo "PASS"
