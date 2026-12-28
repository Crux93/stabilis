#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the development bundle as build/StabilisProbe.ofx.bundle, linking the
# Rust engine statically. It holds only the Stabilis effect; with --probe it
# also holds the three probe variants (for measuring what Resolve passes).
# With --install, copies it into /Library/OFX/Plugins/StabilisProbe.ofx.bundle
# (see docs/probe-testing.md). Resolve has to be restarted to load a new build.
#   ofx/dev/build.sh [--probe] [--install]
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"
bundle="$root/build/StabilisProbe.ofx.bundle"
obj="$root/build/obj/dev"
probe=0
install=0
for arg in "$@"; do
    case "$arg" in
        --probe) probe=1 ;;
        --install) install=1 ;;
        *) echo "usage: $0 [--probe] [--install]" >&2; exit 2 ;;
    esac
done
rm -rf "$obj"  # every object in it is linked
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources" "$obj"

cargo="$(command -v cargo || echo "$HOME/.cargo/bin/cargo")"
"$cargo" build --release --manifest-path "$root/Cargo.toml" -p stabilis-ffi

flags=(-O2 -g -mmacosx-version-min=14.0 -fvisibility=hidden -Wall -Wextra -Werror -DSTABILIS_DEV_BUNDLE
       -I"$root/ofx/third_party/openfx/include" -I"$root/ofx/include" -I"$root/ofx/shell" -I"$root/ofx/probe")
if ((probe)); then
    flags+=(-DSTABILIS_WITH_PROBE)
    clang++ -std=c++17 "${flags[@]}" -c "$root/ofx/probe/probe.cpp" -o "$obj/probe.o"
    clang++ -std=c++17 -fobjc-arc "${flags[@]}" -c "$root/ofx/probe/metal_copy.mm" -o "$obj/metal_copy.o"
fi
clang++ -std=c++17 "${flags[@]}" -c "$root/ofx/shell/stabilis_plugin.cpp" -o "$obj/stabilis_plugin.o"
clang++ -std=c++17 "${flags[@]}" -c "$root/ofx/shell/banner.cpp" -o "$obj/banner.o"
clang++ -std=c++17 -fobjc-arc "${flags[@]}" -c "$root/ofx/shell/warp_metal.mm" -o "$obj/warp_metal.o"
clang++ -std=c++17 "${flags[@]}" -c "$here/bundle_main.cpp" -o "$obj/bundle_main.o"
clang++ -bundle -mmacosx-version-min=14.0 -dead_strip \
    -o "$bundle/Contents/MacOS/StabilisProbe.ofx" "$obj"/*.o "$target/release/libstabilis.a" \
    -framework Metal -framework Foundation -framework CoreFoundation -framework CoreGraphics -framework CoreText \
    -lc -lm
cp "$root/ofx/probe/Info.plist" "$bundle/Contents/Info.plist"
cp "$root/ofx/shell/icon/"* "$bundle/Contents/Resources/"
codesign --force --sign - "$bundle"
if ((probe)); then echo "built $bundle (Stabilis and the probe)"; else echo "built $bundle (Stabilis only)"; fi

if ((install)); then
    dest="/Library/OFX/Plugins/StabilisProbe.ofx.bundle"
    if [[ ! -w "$dest" ]]; then
        echo "No write access to $dest (see docs/probe-testing.md)."
        exit 1
    fi
    rsync -a --delete "$bundle/" "$dest/"
    echo "installed $dest (restart Resolve to load it)"
fi
