#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the out-of-host harness for macOS as build/harness, with the Metal
# path (ofx/CMakeLists.txt builds it for Windows and Linux). It links the
# engine as a dylib to compute the expected map; the plugin under test links
# its own copy.
#   ofx/dev/build.sh && ofx/harness/build.sh
#   build/harness build/StabilisProbe.ofx.bundle/Contents/MacOS/StabilisProbe.ofx CLIP FRAME [FOCAL_MM]
# For a clip the engine refuses it checks the red strip; with HARNESS_MUST_STABILIZE=1 it fails.
# HARNESS_BANNER=DIR saves the strips there.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"
mkdir -p "$root/build"

cargo="$(command -v cargo || echo "$HOME/.cargo/bin/cargo")"
"$cargo" build --release --manifest-path "$root/Cargo.toml" -p stabilis-ffi
clang++ -std=c++17 -O2 -g -fobjc-arc -Wall -Wextra -Werror -DHARNESS_METAL \
    -I"$root/ofx/third_party/openfx/include" -I"$root/ofx/include" -I"$root/ofx/shell" \
    "$here/harness.cpp" "$here/harness_metal.mm" "$root/ofx/shell/platform.cpp" -o "$root/build/harness" \
    -framework Metal -framework Foundation \
    -L"$target/release" -lstabilis -Wl,-rpath,"$target/release"
echo "built $root/build/harness"
