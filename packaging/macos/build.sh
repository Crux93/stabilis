#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the installer, dist/Stabilis-<version>.pkg, and its checksum (.sha256).
#   packaging/macos/build.sh [--dirty]
# The version comes from the root Cargo.toml. The package has to match its commit,
# so a working tree with changes is refused; --dirty builds it anyway and adds
# "-dirty" to the name. The package installs
#   /Library/OFX/Plugins/Stabilis.ofx.bundle (universal: arm64 + x86_64)
#   /Library/Application Support/Blackmagic Design/DaVinci Resolve/
#     Fusion/Scripts/Edit/Stabilis - *.py
#     Workflow Integration Plugins/io.github.hocide.stabilis
# Only the bundle is payload, rooted in its own folder; scripts/postinstall copies
# the rest. A payload lists every folder on the way to its files, and Resolve's
# folders must keep their owner and mode.
#
# Without these variables the plugin is signed ad hoc and the package is not signed,
# so macOS asks the user to confirm opening it:
#   APP_IDENTITY        "Developer ID Application: …", signs the plugin
#   INSTALLER_IDENTITY  "Developer ID Installer: …", signs the package
#   NOTARY_PROFILE      profile stored with "xcrun notarytool store-credentials";
#                       notarizes the package (needs both identities)
# The plugin has the same identifier as the development bundle (ofx/dev): do not
# install both on one Mac.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
cd "$root"  # rustup picks the pinned toolchain by the current folder

fail() { echo "error: $*" >&2; exit 1; }

allow_dirty=0
for arg in "$@"; do
    case "$arg" in
        --dirty) allow_dirty=1 ;;
        *) echo "usage: $0 [--dirty]" >&2; exit 2 ;;
    esac
done
app_identity="${APP_IDENTITY:-}"
installer_identity="${INSTALLER_IDENTITY:-}"
notary_profile="${NOTARY_PROFILE:-}"
if [[ -n $notary_profile && ( -z $app_identity || -z $installer_identity ) ]]; then
    fail "NOTARY_PROFILE needs APP_IDENTITY and INSTALLER_IDENTITY"
fi

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
[[ -n $version ]] || fail "no version in Cargo.toml"
name="Stabilis-$version"
# A source archive has no git history: the build works, only the commit is unknown
commit="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
if [[ $commit != unknown && -n "$(git status --porcelain)" ]]; then
    ((allow_dirty)) || fail "the working tree has uncommitted changes; commit them, or use --dirty for a test build"
    commit+="-dirty"
    name+="-dirty"
fi

cargo="$(command -v cargo || echo "$HOME/.cargo/bin/cargo")"
out="$root/build/release"
bundle="$out/Stabilis.ofx.bundle"
rm -rf "$out"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources" "$root/dist"

fill_in() { sed "s/@VERSION@/$version/g" "$1" > "$2"; }

# Panic messages carry source paths: keep the builder's home folder out of the binary.
# The last matching prefix wins; 0x1f separates the flags, so paths may hold spaces.
sep=$'\x1f'
rustflags="--remap-path-prefix=$HOME=/home"
rustflags+="${sep}--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
rustflags+="${sep}--remap-path-prefix=$root=/stabilis"

flags=(-O2 -mmacosx-version-min=14.0 -fvisibility=hidden -Wall -Wextra -Werror "-DSTABILIS_COMMIT=\"$commit\""
       -I"$root/ofx/third_party/openfx/include" -I"$root/ofx/include" -I"$root/ofx/shell")
slices=()
for arch in arm64 x86_64; do
    if [[ $arch == arm64 ]]; then target=aarch64-apple-darwin; else target=x86_64-apple-darwin; fi
    CARGO_ENCODED_RUSTFLAGS="$rustflags" MACOSX_DEPLOYMENT_TARGET=14.0 \
        "$cargo" build --release --locked -p stabilis-ffi --target "$target"
    obj="$out/obj/$arch"
    mkdir -p "$obj"
    clang++ -arch "$arch" -std=c++17 "${flags[@]}" -c "$root/ofx/shell/stabilis_plugin.cpp" -o "$obj/stabilis_plugin.o"
    clang++ -arch "$arch" -std=c++17 "${flags[@]}" -c "$root/ofx/shell/banner.cpp" -o "$obj/banner.o"
    clang++ -arch "$arch" -std=c++17 -fobjc-arc "${flags[@]}" -c "$root/ofx/shell/warp_metal.mm" -o "$obj/warp_metal.o"
    # Export only the two OpenFX entry points, so the engine's symbols stay private and get stripped
    clang++ -arch "$arch" -bundle -mmacosx-version-min=14.0 -dead_strip -o "$obj/Stabilis.ofx" \
        -Wl,-exported_symbol,_OfxGetNumberOfPlugins -Wl,-exported_symbol,_OfxGetPlugin \
        "$obj/stabilis_plugin.o" "$obj/banner.o" "$obj/warp_metal.o" \
        "${CARGO_TARGET_DIR:-$root/target}/$target/release/libstabilis.a" \
        -framework Metal -framework Foundation -framework CoreFoundation -framework CoreGraphics -framework CoreText \
        -lc -lm
    strip -x "$obj/Stabilis.ofx"
    slices+=("$obj/Stabilis.ofx")
done
lipo -create -output "$bundle/Contents/MacOS/Stabilis.ofx" "${slices[@]}"
fill_in "$root/ofx/shell/Info.plist" "$bundle/Contents/Info.plist"
cp "$root/ofx/shell/icon/"* "$root/LICENSE" "$bundle/Contents/Resources/"
python3 "$here/third_party_licenses.py" "$root" "$version" "$cargo" \
    > "$bundle/Contents/Resources/THIRD_PARTY_LICENSES.txt"
cp "$("$(dirname "$cargo")/rustc" --print sysroot)/share/doc/rust/COPYRIGHT-library.html" \
    "$bundle/Contents/Resources/RUST_LIBRARY_LICENSES.html"
if [[ -n $app_identity ]]; then
    codesign --force --options runtime --timestamp --sign "$app_identity" "$bundle"
else
    codesign --force --sign - "$bundle"
fi

# What scripts/postinstall puts into Resolve's folders
scripts="$out/scripts"
integration="$scripts/resolve/io.github.hocide.stabilis"
mkdir -p "$scripts/resolve/Edit" "$integration"
install -m 755 "$here/scripts/preinstall" "$here/scripts/postinstall" "$scripts/"
cp "$root/resolve-scripts/Edit/"*.py "$scripts/resolve/Edit/"
cp "$root/resolve-integration/io.github.hocide.stabilis/"*.{js,html,xml,json} "$integration/"
sed -i '' "s|<Version>[^<]*</Version>|<Version>$version</Version>|" "$integration/manifest.xml"
sed -i '' "s|\"version\": \"[^\"]*\"|\"version\": \"$version\"|" "$integration/package.json"
pkgbuild --root "$bundle" --scripts "$scripts" --identifier io.github.hocide.stabilis.pkg --version "$version" \
    --install-location /Library/OFX/Plugins/Stabilis.ofx.bundle --ownership recommended "$out/Stabilis.pkg"

# Installer with its welcome and closing pages
resources="$out/resources"
mkdir -p "$resources"
for f in welcome.html conclusion.html; do fill_in "$here/resources/$f" "$resources/$f"; done
fill_in "$here/distribution.xml" "$out/distribution.xml"
productbuild --distribution "$out/distribution.xml" --resources "$resources" --package-path "$out" "$out/product.pkg"
mkdir "$out/product"
(cd "$out/product" && xar -xf "$out/product.pkg")
# pkgbuild adds the extended attributes of the files as "._" files: marks that macOS
# puts on files on the builder's Mac, download records too. Take them out again
component="$out/product/Stabilis.pkg"
for archive in Payload Scripts; do
    tar --format odc --exclude '._*' -czf "$out/clean" "@$component/$archive"
    mv -f "$out/clean" "$component/$archive"
done
lsbom "$component/Bom" | grep -v '/\._' > "$out/bom.txt"
mkbom -i "$out/bom.txt" "$component/Bom"
sed -i '' "s|numberOfFiles=\"[0-9]*\"|numberOfFiles=\"$(($(wc -l < "$out/bom.txt")))\"|" "$component/PackageInfo"
# productbuild stores the builder's account name with every file in the archive:
# pack the same files again with nothing but their name, mode and data
(cd "$out/product" && xar --distribution --compression=none -cf "$out/plain.pkg" ./*)
pkg="$out/$name.pkg"
if [[ -n $installer_identity ]]; then
    productsign --sign "$installer_identity" --timestamp "$out/plain.pkg" "$pkg"
else
    mv "$out/plain.pkg" "$pkg"
fi
if [[ -n $notary_profile ]]; then
    xcrun notarytool submit "$pkg" --keychain-profile "$notary_profile" --wait
    xcrun stapler staple "$pkg"  # fails if the notary service refused the package
    spctl --assess --type install -vv "$pkg"
fi

# Check the finished package, not the files it was made from
check="$out/check"
pkgutil --expand-full "$pkg" "$check"
xar --dump-toc="$check/toc.xml" -f "$pkg"
plugin="$check/Stabilis.pkg/Payload/Contents/MacOS/Stabilis.ofx"
codesign --verify --strict "$check/Stabilis.pkg/Payload"
mkdir "$out/raw"
(cd "$out/raw" && xar -xf "$pkg")
listed="$(lsbom -s "$out/raw/Stabilis.pkg/Bom")"
for archive in Payload Scripts; do
    listed+=$'\n'"$(gunzip -c "$out/raw/Stabilis.pkg/$archive" | cpio -it --quiet)"
done
if grep '/\._' <<< "$listed"; then fail "the package holds the files above, made from extended attributes"; fi
for arch in arm64 x86_64; do
    lipo "$plugin" -verify_arch "$arch" || fail "the plugin has no $arch code"
    exported="$(nm -arch "$arch" -gU "$plugin" | awk '{print $NF}' | sort | xargs)"
    [[ $exported == "_OfxGetNumberOfPlugins _OfxGetPlugin" ]] || fail "$arch exports: $exported"
    minimum="$(otool -arch "$arch" -l "$plugin" | awk '$1 == "minos" {print $2}')"
    [[ $minimum == 14.0 ]] || fail "$arch needs macOS $minimum instead of 14.0"
done
if grep -rlF "@VERSION@" "$check"; then fail "the files above still hold the @VERSION@ placeholder"; fi
if grep -rlaF "$HOME" "$check"; then fail "the files above hold the path of your home folder"; fi
# productbuild would store the account name in the archive's table of contents
user="$(id -un)"
if grep -qF "<user>$user</user>" "$check/toc.xml" || grep -rlaF "/Users/$user/" "$check"; then
    fail "the package holds your account name ($user)"
fi

mv -f "$pkg" "$root/dist/"
(cd "$root/dist" && shasum -a 256 "$name.pkg" > "$name.pkg.sha256")

echo
echo "built dist/$name.pkg (version $version, commit $commit)"
cat "$root/dist/$name.pkg.sha256"
if [[ -n $notary_profile ]]; then
    echo "kind: signed and notarized; macOS opens it without a warning"
elif [[ -n $installer_identity ]]; then
    echo "kind: signed but NOT notarized; macOS blocks a downloaded copy until the user allows it"
else
    echo "kind: NOT signed${app_identity:+ (only the plugin in it is)}; macOS blocks a downloaded copy until the user allows it"
fi
if [[ $commit == *-dirty ]]; then
    echo "test build: contains uncommitted changes, do not publish it"
elif [[ $commit != unknown && "$(git tag --points-at HEAD)" != *"v$version"* ]]; then
    echo "note: the package links to the source at tag v$version; put that tag on commit $commit when you publish it"
fi
