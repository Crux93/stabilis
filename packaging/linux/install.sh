#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Installs Stabilis for DaVinci Resolve, updates it, or removes it (uninstall.sh calls this
# script with --uninstall). It takes away only the bundle and the scripts of the same names as
# the ones next to it. For tests: DESTDIR=FOLDER ./install.sh works below FOLDER instead of /.
set -euo pipefail
umask 022

usage() {
    cat <<'TEXT'
Usage: ./install.sh      installs Stabilis for DaVinci Resolve, or updates it
       ./uninstall.sh    removes it

The effect goes to /usr/OFX/Plugins. The scripts for Resolve's menu go to
/opt/resolve/Fusion/Scripts/Edit, or, if that folder does not exist, to
~/.local/share/DaVinciResolve/Fusion/Scripts/Edit in your home folder.
Quit DaVinci Resolve first. You are asked for your password (sudo) only if
you may not write to these folders yourself.
TEXT
}

fail() { echo "error: $*" >&2; exit 1; }

action=install
for arg in "$@"; do
    case "$arg" in
        --uninstall) action=uninstall ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done

here="$(cd "$(dirname "$0")" && pwd)"
[[ -f $here/Stabilis.ofx.bundle/Contents/Linux-x86-64/Stabilis.ofx ]] ||
    fail "files are missing next to this script. Unpack the whole archive and run it from there."

# With "sudo ./install.sh" the home folder is still the user's, not root's
user=""
home="$HOME"
if ((EUID == 0)) && [[ -n ${SUDO_USER:-} && $SUDO_USER != root ]]; then
    user="$SUDO_USER"
    home="$(getent passwd "$user" | cut -d: -f6 || true)"
    [[ -n $home ]] || fail "no home folder found for $user"
fi

plugins="${DESTDIR:-}/usr/OFX/Plugins"
bundle="$plugins/Stabilis.ofx.bundle"
shared_scripts="${DESTDIR:-}/opt/resolve/Fusion/Scripts/Edit"
own_scripts="${DESTDIR:-}$home/.local/share/DaVinciResolve/Fusion/Scripts/Edit"

# change FOLDER COMMAND...: runs the command, with sudo if this user may not write to FOLDER.
# If FOLDER does not exist yet, the closest one above it counts
change() {
    local folder="$1"
    shift
    while [[ ! -e $folder ]]; do folder="$(dirname "$folder")"; done
    if [[ -w $folder ]]; then
        "$@"
    elif command -v sudo > /dev/null; then
        sudo "$@"
    else
        fail "you may not write to $folder. Run this script as root."
    fi
}

# Files in the home folder must belong to the user
as_user() {
    if [[ -n $user ]]; then sudo -u "$user" "$@"; else "$@"; fi
}

there() { [[ -e $1 || -L $1 ]]; }

if command -v pgrep > /dev/null && pgrep -x resolve > /dev/null; then
    fail "DaVinci Resolve is running. Save your work, quit Resolve and run this script again."
fi

# The scripts are taken from both places: Resolve may have come to /opt/resolve since the last time
found=0
if there "$bundle"; then
    change "$plugins" rm -rf "$bundle"
    found=1
fi
for file in "$here/scripts/"*.py; do
    name="$(basename "$file")"
    if there "$shared_scripts/$name"; then
        change "$shared_scripts" rm -f "$shared_scripts/$name"
        found=1
    fi
    if there "$own_scripts/$name"; then
        as_user rm -f "$own_scripts/$name"
        found=1
    fi
done

if [[ $action == uninstall ]]; then
    if ((found)); then echo "Stabilis was removed."; else echo "Stabilis is not installed."; fi
    notes="$home/.local/share/Stabilis"
    if [[ -d ${DESTDIR:-}$notes ]]; then
        echo "Its log and its notes about your timelines are still in $notes. You can delete that folder."
    fi
    exit 0
fi

change "$plugins" mkdir -p "$plugins"
change "$plugins" cp -R "$here/Stabilis.ofx.bundle" "$plugins/"
change "$plugins" chmod -R u=rwX,go=rX "$bundle"
if [[ -d $shared_scripts ]]; then
    scripts="$shared_scripts"
    for file in "$here/scripts/"*.py; do
        change "$scripts" cp "$file" "$scripts/"
        change "$scripts" chmod 644 "$scripts/$(basename "$file")"
    done
else
    scripts="$own_scripts"
    as_user mkdir -p "$scripts"
    as_user cp "$here/scripts/"*.py "$scripts/"
fi

cat <<TEXT
Stabilis is installed:
  the effect in   $bundle
  the scripts in  $scripts
Start DaVinci Resolve. On the Edit page open Effects > Open FX > Filters and drag
Stabilis onto a clip. The scripts are in Workspace > Scripts and need Resolve Studio.

This is a test version: nobody has tried it in DaVinci Resolve on Linux yet.
Please tell us how it works: https://github.com/Hocide/stabilis/issues
TEXT
