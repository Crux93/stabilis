#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Tests install.sh and uninstall.sh in a throwaway folder, with a stand-in for the plugin.
# Runs on Linux and macOS, needs no password and changes nothing outside that folder.
#   packaging/linux/test/scripts_test.sh
set -euo pipefail

linux="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'chmod -R u+w "$work"; rm -rf "$work"' EXIT

fail() { echo "FAIL: $test: $*" >&2; exit 1; }

# An unpacked archive in a folder with an awkward name
package="$work/it's a \$folder"
mkdir -p "$package/scripts" "$package/Stabilis.ofx.bundle/Contents/Linux-x86-64"
cp "$linux/install.sh" "$linux/uninstall.sh" "$package/"
cp "$linux/../../resolve-scripts/Edit/"*.py "$package/scripts/"
echo plugin > "$package/Stabilis.ofx.bundle/Contents/Linux-x86-64/Stabilis.ofx"

# Stand-ins: sudo notes what it was asked for and lifts the write protection of the folder for
# the plugins meanwhile, pgrep finds Resolve when the file "running" exists
mkdir "$work/bin"
cat > "$work/bin/sudo" <<'SUDO'
#!/bin/bash
echo "$*" >> "$WORK/sudo.log"
chmod u+w "$DESTDIR/usr/OFX/Plugins"
"$@"
chmod a-w "$DESTDIR/usr/OFX/Plugins"
SUDO
cat > "$work/bin/pgrep" <<'PGREP'
#!/bin/bash
[[ "$*" == "-x resolve" && -e $WORK/running ]]
PGREP
chmod +x "$work/bin/"*
export WORK="$work" PATH="$work/bin:$PATH" HOME="/home/a user"
unset SUDO_USER

begin() {  # begin NAME: a new fake root that holds something of another plugin and of the user
    test="$1"
    chmod -R u+w "$work"
    rm -rf "$work/root" "$work/sudo.log" "$work/running"
    export DESTDIR="$work/root"
    plugins="$DESTDIR/usr/OFX/Plugins"
    shared="$DESTDIR/opt/resolve/Fusion/Scripts/Edit"
    own="$DESTDIR$HOME/.local/share/DaVinciResolve/Fusion/Scripts/Edit"
    mkdir -p "$plugins/Other.ofx.bundle" "$own"
    echo other > "$own/Other.py"
    echo mine > "$own/Stabilis - my own copy.py"
}
installed() {  # installed FOLDER: the bundle, and the scripts in FOLDER and nowhere else
    [[ "$(cat "$plugins/Stabilis.ofx.bundle/Contents/Linux-x86-64/Stabilis.ofx")" == plugin ]] || fail "no plugin"
    [[ -z "$(find "$plugins/Stabilis.ofx.bundle" "$1" ! -perm -044)" ]] || fail "other users cannot read all files"
    for file in "$package/scripts/"*.py; do
        cmp -s "$file" "$1/$(basename "$file")" || fail "$(basename "$file") is not in $1"
        [[ "$(find "$DESTDIR" -name "$(basename "$file")" | wc -l)" -eq 1 ]] || fail "$(basename "$file") is there twice"
    done
}
others_untouched() {
    [[ -d $plugins/Other.ofx.bundle && -f $own/Other.py && -f "$own/Stabilis - my own copy.py" ]] ||
        fail "files of others are gone"
}

begin "Resolve in /opt/resolve, installed twice, then removed"
mkdir -p "$shared"
echo other > "$shared/Other.py"
"$package/install.sh" > "$work/out"
installed "$shared"
grep -qF "$shared" "$work/out" || fail "the folder of the scripts is not named"
touch "$plugins/Stabilis.ofx.bundle/leftover"
echo old > "$shared/Stabilis - Update Ranges.py"
(cd "$package" && ./install.sh > /dev/null)
installed "$shared"
[[ ! -e $plugins/Stabilis.ofx.bundle/leftover ]] || fail "a file of the earlier version is left"
others_untouched
"$package/uninstall.sh" > "$work/out"
grep -q "was removed" "$work/out" || fail "said $(cat "$work/out")"
[[ -f $shared/Other.py ]] || fail "a script of others is gone"
others_untouched
[[ "$(find "$DESTDIR" -name '*tabilis*')" == "$own/Stabilis - my own copy.py" ]] || fail "something is left"
"$package/uninstall.sh" | grep -q "not installed" || fail "does not say that there is nothing to remove"
[[ ! -e $work/sudo.log ]] || fail "asked for sudo: $(cat "$work/sudo.log")"

begin "no folder in /opt/resolve"
"$package/install.sh" > /dev/null
installed "$own"
others_untouched

begin "Resolve comes to /opt/resolve later"
"$package/install.sh" > /dev/null
mkdir -p "$shared"
"$package/install.sh" > /dev/null
installed "$shared"
others_untouched

begin "no other plugin and no Resolve yet"
rm -rf "$DESTDIR"
mkdir "$DESTDIR"
"$package/install.sh" > /dev/null
installed "$own"

begin "a link instead of the bundle"
mkdir "$work/root/elsewhere"
touch "$work/root/elsewhere/keep"
ln -s "$work/root/elsewhere" "$plugins/Stabilis.ofx.bundle"
"$package/install.sh" > /dev/null
installed "$own"
[[ -f $work/root/elsewhere/keep && ! -L $plugins/Stabilis.ofx.bundle ]] || fail "followed the link"

if ((EUID != 0)); then  # root may write everywhere
    begin "a system folder that needs sudo, a home folder that does not"
    chmod a-w "$plugins"
    "$package/install.sh" > /dev/null
    installed "$own"
    grep -qF "cp -R" "$work/sudo.log" || fail "did not use sudo"
    ! grep -qF "$HOME" "$work/sudo.log" || fail "used sudo in the home folder"
fi

begin "the user's notes stay"
notes="$DESTDIR$HOME/.local/share/Stabilis"
mkdir -p "$notes"
echo '{}' > "$notes/ranges.json"
"$package/install.sh" > /dev/null
"$package/uninstall.sh" > "$work/out"
[[ -f $notes/ranges.json ]] || fail "they are gone"
grep -qF "$HOME/.local/share/Stabilis" "$work/out" || fail "does not say where they are"

begin "Resolve is running"
"$package/install.sh" > /dev/null
touch "$work/running"
for script in install.sh uninstall.sh; do
    if "$package/$script" > "$work/out" 2>&1; then fail "$script went on"; fi
    grep -q "quit Resolve" "$work/out" || fail "$script said $(cat "$work/out")"
done
installed "$own"

begin "options"
for script in install.sh uninstall.sh; do
    "$package/$script" --help | grep -q "^Usage" || fail "$script --help"
    code=0
    "$package/$script" --nonsense > /dev/null 2>&1 || code=$?
    [[ $code == 2 ]] || fail "$script takes an unknown option, code $code"
done
[[ ! -e $plugins/Stabilis.ofx.bundle ]] || fail "installed something"

begin "an incomplete archive"
mkdir "$work/alone"
cp "$linux/install.sh" "$work/alone/"
if "$work/alone/install.sh" > "$work/out" 2>&1; then fail "went on"; fi
grep -q "whole archive" "$work/out" || fail "said $(cat "$work/out")"

echo "PASS"
