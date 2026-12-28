#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds build/StabilisProbe.ofx.bundle. With --install, also copies it into
# /Library/OFX/Plugins (the bundle folder there must already belong to you;
# see the message below). Resolve has to be restarted to load a new build.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
bundle="$root/build/StabilisProbe.ofx.bundle"
obj="$root/build/obj/probe"
mkdir -p "$bundle/Contents/MacOS" "$obj"

flags=(-O2 -g -mmacosx-version-min=14.0 -fvisibility=hidden -Wall -Wextra -Werror
       -I"$root/ofx/third_party/openfx/include" -I"$root/ofx/include")
clang++ -std=c++17 "${flags[@]}" -c "$here/probe.cpp" -o "$obj/probe.o"
clang++ -std=c++17 -fobjc-arc "${flags[@]}" -c "$here/metal_copy.mm" -o "$obj/metal_copy.o"
clang++ -bundle -mmacosx-version-min=14.0 -framework Metal -framework Foundation \
    -o "$bundle/Contents/MacOS/StabilisProbe.ofx" "$obj/probe.o" "$obj/metal_copy.o"
cp "$here/Info.plist" "$bundle/Contents/Info.plist"
codesign --force --sign - "$bundle"
echo "built $bundle"

if [[ "${1:-}" == "--install" ]]; then
    dest="/Library/OFX/Plugins/StabilisProbe.ofx.bundle"
    if [[ ! -w "$dest" ]]; then
        echo "No write access to $dest. Create it once with:"
        echo "  sudo mkdir -p \"$dest\" && sudo chown -R \"$USER\" \"$dest\""
        exit 1
    fi
    rsync -a --delete "$bundle/" "$dest/"
    echo "installed $dest (restart Resolve to load it)"
fi
