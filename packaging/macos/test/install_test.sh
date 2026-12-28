#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Installs the package for real, twice, on a throwaway CI machine, and checks that
# everything is in place and that folders which existed keep their owner and mode.
#   packaging/macos/test/install_test.sh PACKAGE
set -euo pipefail

[[ "${GITHUB_ACTIONS:-}" == true ]] || { echo "This changes /Library: run it only on a GitHub Actions machine." >&2; exit 2; }
pkg="$1"
resolve="/Library/Application Support/Blackmagic Design/DaVinci Resolve"
bundle="/Library/OFX/Plugins/Stabilis.ofx.bundle"
integration="$resolve/Workflow Integration Plugins/io.github.hocide.stabilis"

# Folders as Resolve leaves them: some belong to the user, some are open to everyone
sudo mkdir -p "$resolve" /Library/OFX/Plugins
sudo chmod 777 "$resolve"
mkdir -p "$resolve/Fusion/Scripts/Edit"
chmod 750 "$resolve/Fusion"
chmod 777 "$resolve/Fusion/Scripts/Edit"
sudo chown "$(id -un):staff" /Library/OFX/Plugins

folders() {
    stat -f '%Sp %Su:%Sg %N' /Library "/Library/Application Support" "${resolve%/*}" "$resolve" "$resolve/Fusion" \
        "$resolve/Fusion/Scripts" "$resolve/Fusion/Scripts/Edit" /Library/OFX /Library/OFX/Plugins
}
before="$(folders)"
for run in "first installation" "installation over it"; do
    echo "== $run"
    sudo installer -pkg "$pkg" -target / -verboseR
    diff <(echo "$before") <(folders)
    codesign --verify --strict "$bundle"
    [[ -f "$resolve/Fusion/Scripts/Edit/Stabilis - Update Ranges.py" ]]
    [[ -f "$resolve/Fusion/Scripts/Edit/Stabilis - Stabilize Selected.py" ]]
    [[ -f "$integration/main.js" && -f "$integration/manifest.xml" ]]
    [[ -z "$(find "$bundle" "$resolve" -name '._*')" ]]
    # A file of the previous version must not survive the second run
    [[ ! -e "$bundle/Contents/Resources/leftover" && ! -e "$integration/leftover" ]]
    sudo touch "$bundle/Contents/Resources/leftover" "$integration/leftover"
done
stat -f '%Sp %Su:%Sg %N' "$bundle" "$integration" "$resolve/Workflow Integration Plugins" "$resolve/Fusion/Scripts/Edit/"*
echo "PASS"
