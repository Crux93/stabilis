#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the Linux version, dist/Stabilis-<version>-Linux.tar.gz, and its checksum (.sha256).
#   packaging/linux/build.sh [--dirty]
# The version comes from the root Cargo.toml. The archive has to match its commit, so a
# working tree with changes is refused; --dirty builds it anyway and adds "-dirty" to the name.
# The archive holds the bundle, the menu scripts and install.sh, which says where they go.
#
# The plugin needs at least the C library of the system it is built on. So build it on Rocky
# Linux 8 (glibc 2.28) with gcc-toolset, cmake and Python 3.9 or newer, as
# .github/workflows/ports.yml does. A plugin that needs a newer glibc is refused.
# The harness and the test of the warp are built too, in build/linux/cmake.
set -euo pipefail
umask 022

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
name+="-Linux"
# The texts link to the source at the tag of this version. Until the commit carries that tag, they
# link to the commit itself and name it
ref="v$version"
label="$version"
if [[ $commit != unknown && -z "$(git tag --points-at HEAD --list "$ref")" ]]; then
    ref="$(git rev-parse HEAD)"
    label="$version (commit $commit)"
fi
time="$(git log -1 --format=%ct 2>/dev/null || date +%s)"

cargo="$(command -v cargo || echo "$HOME/.cargo/bin/cargo")"
out="$root/build/linux"
package="$out/$name"
resources="$package/Stabilis.ofx.bundle/Contents/Resources"
rm -rf "$out"
mkdir -p "$package/scripts" "$root/dist"

cmake -S ofx -B "$out/cmake" -DCMAKE_BUILD_TYPE=Release "-DSTABILIS_COMMIT=$commit"
cmake --build "$out/cmake" --parallel
cmake --install "$out/cmake" --prefix "$package"
python3 packaging/third_party_licenses.py "$root" "$ref" "$cargo" x86_64-unknown-linux-gnu \
    > "$resources/THIRD_PARTY_LICENSES.txt"
cp "$("$(dirname "$cargo")/rustc" --print sysroot)/share/doc/rust/COPYRIGHT-library.html" \
    "$resources/RUST_LIBRARY_LICENSES.html"
cp resolve-scripts/Edit/*.py "$package/scripts/"
cp "$here/install.sh" "$here/uninstall.sh" "$package/"
sed -e "s/@VERSION@/$label/g" -e "s/@REF@/$ref/g" "$here/README.txt" > "$package/README.txt"
chmod -R u=rwX,go=rX "$package"
# Nothing about the builder: no account name, and the time of the commit instead of now
archive="$out/$name.tar.gz"
tar -C "$out" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$time" -cf - "$name" | gzip -n > "$archive"

# Check the finished archive, not the files it was made from
check="$out/check"
mkdir "$check"
tar -C "$check" -xzf "$archive"
for file in install.sh uninstall.sh; do [[ -x $check/$name/$file ]] || fail "$file cannot be run"; done
binaries="$check/$name/Stabilis.ofx.bundle/Contents/Linux-x86-64"
[[ "$(ls "$binaries")" == Stabilis.ofx ]] || fail "expected only Stabilis.ofx in the bundle: $(ls "$binaries")"
plugin="$binaries/Stabilis.ofx"
exported="$(nm -D --defined-only "$plugin" | awk '{print $NF}' | sort | xargs)"
[[ $exported == "OfxGetNumberOfPlugins OfxGetPlugin" ]] || fail "the plugin exports: $exported"
# Resolve has a C++ library of its own: only the system's C library may be needed
needed="$(objdump -p "$plugin" | awk '$1 == "NEEDED" {print $2}' | sort | xargs)"
for library in $needed; do
    case "$library" in
        libc.so.6 | libm.so.6 | libdl.so.2 | libpthread.so.0 | librt.so.1 | libutil.so.1 | libgcc_s.so.1) ;;
        ld-linux-x86-64.so.2) ;;
        *) fail "the plugin needs $library" ;;
    esac
done
glibc="$(objdump -T "$plugin" | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1)"
[[ "$(printf '%s\n' "$glibc" GLIBC_2.28 | sort -V | tail -1)" == GLIBC_2.28 ]] || fail "the plugin needs $glibc"
if grep -rlF -e "@VERSION@" -e "@REF@" "$check"; then fail "the files above still hold a placeholder"; fi
for folder in "$HOME" "${CARGO_HOME:-$HOME/.cargo}" "$root"; do
    if grep -rlaF "$folder/" "$check"; then fail "the files above hold the path $folder of this computer"; fi
done

mv -f "$archive" "$root/dist/"
(cd "$root/dist" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")

echo
echo "built dist/$name.tar.gz (version $version, commit $commit)"
cat "$root/dist/$name.tar.gz.sha256"
echo "the plugin needs $glibc and $needed"
if [[ $commit == *-dirty ]]; then
    echo "test build: contains uncommitted changes, do not publish it"
elif [[ $label != "$version" ]]; then
    echo "note: commit $commit does not have the tag v$version, so the archive names and links to the commit"
fi
