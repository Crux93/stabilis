#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the Windows installer, dist/Stabilis-<version>-Windows.exe, and its checksum (.sha256).
#   packaging/windows/build.sh [--dirty]
# The version comes from the root Cargo.toml. The installer has to match its commit, so a
# working tree with changes is refused; --dirty builds it anyway and adds "-dirty" to the name.
# stabilis.iss says what goes where. The installer is not signed, so Windows asks the user to
# confirm opening it.
#
# Run it in Git Bash, with git's core.autocrlf off. It needs Visual Studio (or its build tools)
# with C++ and CMake, Rust, Python 3.9 or newer and Inno Setup 6.3 or newer.
# The harness and the test of the warp are built too, in build/windows/cmake/Release.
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
name+="-Windows"
# The texts link to the source at the tag of this version. Until the commit carries that tag, they
# link to the commit itself and name it
ref="v$version"
label="$version"
if [[ $commit != unknown && -z "$(git tag --points-at HEAD --list "$ref")" ]]; then
    ref="$(git rev-parse HEAD)"
    label="$version (commit $commit)"
fi

# Programs that are usually not on the PATH
programs="$(cygpath -u "$(printenv 'ProgramFiles(x86)')")"
iscc="$(command -v iscc || echo "$programs/Inno Setup 6/ISCC.exe")"
[[ -f $iscc ]] || fail "Inno Setup 6 was not found"
studio="$("$programs/Microsoft Visual Studio/Installer/vswhere.exe" -latest -products '*' -property installationPath |
    tr -d '\r')"
for dumpbin in "$(cygpath -u "$studio")/VC/Tools/MSVC/"*/bin/Hostx64/x64/dumpbin.exe; do :; done  # the newest
[[ -f $dumpbin ]] || fail "Visual Studio with C++ was not found"
cargo="$(cygpath -m "$(command -v cargo || echo "$HOME/.cargo/bin/cargo")")"
cargo="${cargo%.exe}.exe"

out="$root/build/windows"
stage="$out/stage"
bundle="$stage/Stabilis.ofx.bundle"
integration="$stage/integration"
rm -rf "$out"
mkdir -p "$stage/scripts" "$integration" "$root/dist"

# Without a generator CMake takes the newest Visual Studio, which finds its compiler by itself
cmake -S ofx -B "$out/cmake" -A x64 "-DSTABILIS_COMMIT=$commit"
cmake --build "$out/cmake" --config Release --parallel
cmake --install "$out/cmake" --config Release --prefix "$stage"
python packaging/third_party_licenses.py "$(cygpath -m "$root")" "$ref" "$cargo" x86_64-pc-windows-msvc \
    > "$bundle/Contents/Resources/THIRD_PARTY_LICENSES.txt"
sysroot="$("${cargo%cargo.exe}rustc.exe" --print sysroot | tr -d '\r')"
cp "$(cygpath -u "$sysroot")/share/doc/rust/COPYRIGHT-library.html" \
    "$bundle/Contents/Resources/RUST_LIBRARY_LICENSES.html"
cp resolve-scripts/Edit/*.py "$stage/scripts/"
cp resolve-integration/io.github.hocide.stabilis/*.{js,html} "$integration/"
sed "s|<Version>[^<]*</Version>|<Version>$version</Version>|" \
    resolve-integration/io.github.hocide.stabilis/manifest.xml > "$integration/manifest.xml"
sed "s|\"version\": \"[^\"]*\"|\"version\": \"$version\"|" \
    resolve-integration/io.github.hocide.stabilis/package.json > "$integration/package.json"
for file in welcome.txt conclusion.txt; do
    sed -e "s/@VERSION@/$label/g" -e "s/@REF@/$ref/g" -e $'s/$/\r/' "$here/$file" > "$stage/$file"
done

# Check what goes into the installer; test/install_test.sh checks what it installs
binaries="$bundle/Contents/Win64"
[[ "$(ls "$binaries")" == Stabilis.ofx ]] || fail "expected only Stabilis.ofx in the bundle: $(ls "$binaries")"
plugin="$binaries/Stabilis.ofx"
exported="$("$dumpbin" -nologo -exports "$plugin" | tr -d '\r' |
    awk '$1 ~ /^[0-9]+$/ && $2 ~ /^[0-9A-F]+$/ && $3 ~ /^[0-9A-F]+$/ && length($3) == 8 {print $4}' | sort | xargs)"
[[ $exported == "OfxGetNumberOfPlugins OfxGetPlugin" ]] || fail "the plugin exports: $exported"
"$dumpbin" -nologo -headers "$plugin" | grep 'machine (x64)' > /dev/null || fail "the plugin is not for x64"
# The Visual C++ runtime is in the plugin: a user may not have it, or an older one
needed="$("$dumpbin" -nologo -dependents "$plugin" | tr -d '\r' | awk 'tolower($1) ~ /\.dll$/ && NF == 1 {print $1}' | xargs)"
[[ -n $needed ]] || fail "cannot read which libraries the plugin needs"
for library in $needed; do
    case "$(tr '[:upper:]' '[:lower:]' <<< "$library")" in
        vcruntime* | msvcp* | msvcr* | concrt* | vcomp* | ucrtbase* | api-ms-win-crt-*) fail "the plugin needs $library" ;;
    esac
done
if grep -rlF -e "@VERSION@" -e "@REF@" "$stage"; then fail "the files above still hold a placeholder"; fi
for folder in "$HOME" "${CARGO_HOME:-$HOME/.cargo}" "$root"; do
    # /c/folder, C:/folder, C:\folder and, as text inside text, C:\\folder
    windows="$(cygpath -w "$folder")"
    for path in "$(cygpath -u "$folder")" "$(cygpath -m "$folder")" "$windows" "$(sed 's/\\/&&/g' <<< "$windows")"; do
        if LC_ALL=C grep -rliaF -e "$path" "$stage"; then fail "the files above hold the path $path of this computer"; fi
    done
done

# Without the variable Git Bash would take the options for paths
MSYS2_ARG_CONV_EXCL='*' "$iscc" "/DVersion=$version" "/DStage=$(cygpath -w "$stage")" "/O$(cygpath -w "$out")" \
    "/F$name" "$(cygpath -w "$here/stabilis.iss")"

mv -f "$out/$name.exe" "$root/dist/"
# Not the output of sha256sum itself, which marks the file as binary on Windows
(cd "$root/dist" && printf '%s  %s\n' "$(sha256sum "$name.exe" | cut -d ' ' -f 1)" "$name.exe" > "$name.exe.sha256")

echo
echo "built dist/$name.exe (version $version, commit $commit)"
cat "$root/dist/$name.exe.sha256"
echo "the plugin needs $needed"
echo "kind: NOT signed; Windows warns about a downloaded copy until the user allows it"
if [[ $commit == *-dirty ]]; then
    echo "test build: contains uncommitted changes, do not publish it"
elif [[ $label != "$version" ]]; then
    echo "note: commit $commit does not have the tag v$version, so the installer names and links to the commit"
fi
