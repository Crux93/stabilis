# SPDX-License-Identifier: GPL-3.0-or-later
"""Collects the licenses of the third-party code in the plugin.

Gyroflow (ported code), the Rust standard library, the OpenFX headers, the font
(not on macOS), the C++ library (Linux) and every crate the engine links on the
given Rust targets, with its license expression, authors and the license files
it ships.

  python3 third_party_licenses.py REPO REF CARGO TARGET... > THIRD_PARTY_LICENSES.txt

REF is the tag or the commit with the source of this version. Run it in the
repository, so that rustup picks the pinned toolchain.
"""

from __future__ import annotations  # the Python of the Xcode command line tools is 3.9

import json
import subprocess
import sys
from pathlib import Path

LICENSE_PREFIXES = ("license", "licence", "copying", "notice", "unlicense", "copyright")
RULE = "-" * 78

# The copyright lines are copied from the files at that commit. Keep the list in
# step with the origin note in crates/sony/src/model.rs.
GYROFLOW_COMMIT = "d918ab3594e539f25a67a9f1d2b8e042798f61f7"
GYROFLOW = f"""\
Gyroflow (GPL-3.0-or-later)
Source: https://github.com/gyroflow/gyroflow/tree/{GYROFLOW_COMMIT}

The camera model of Stabilis contains code derived from Gyroflow. It was
modified and ported to this project in 2026. The original files:

src/core/gyro_source/sony.rs
    Copyright © 2024 Adrian <adrian.eddy at gmail>, Vladimir Pinchuk
src/core/gyro_source/splines.rs
    Copyright © 2024 Vladimir Pinchuk (https://github.com/VladimirP1), Adrian <adrian.eddy at gmail>
src/core/stabilization/distortion_models/sony.rs
    Copyright © 2024 Vladimir Pinchuk (https://github.com/VladimirP1)
src/core/stabilization/cpu_undistort.rs
    Copyright © 2021-2022 Adrian <adrian.eddy at gmail>
src/core/gpu/wgpu_undistort.wgsl
    Copyright © 2021-2022 Adrian <adrian.eddy at gmail>

Gyroflow is free software under the GNU General Public License, version 3 or
later. Its text is in the file LICENSE next to this one.
"""


def linked_packages(root: Path, cargo: str, target: str) -> dict:
    """Packages stabilis-ffi is built from on this target, without those of builds and tests."""
    def ask(*args: str) -> str:
        return subprocess.run([cargo, *args, "--locked", "--manifest-path", str(root / "Cargo.toml")],
                              check=True, capture_output=True, encoding="utf-8").stdout

    tree = ask("tree", "--package", "stabilis-ffi", "--target", target, "--edges", "normal", "--prefix", "none")
    linked = {tuple(line.split()[:2]) for line in tree.splitlines()}  # "serde v1.0.229 (…)"
    meta = json.loads(ask("metadata", "--format-version", "1", "--filter-platform", target))
    members = set(meta["workspace_members"])
    return {p["id"]: p for p in meta["packages"] if (p["name"], f"v{p['version']}") in linked and p["id"] not in members}


def license_files(manifest: str) -> list[Path]:
    folder = Path(manifest).parent
    return sorted(f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(LICENSE_PREFIXES))


def source_url(package: dict) -> str | None:
    """Where to get the source of exactly this version (the MPL asks for it)."""
    source = package.get("source") or ""
    if source.startswith("registry+"):
        return f"https://crates.io/crates/{package['name']}/{package['version']}"
    if source.startswith("git+"):
        url, _, commit = source.removeprefix("git+").partition("#")
        return f"{url.partition('?')[0]} (commit {commit})"
    return package.get("repository")


def rust_library(cargo: str) -> str:
    """Notice for the standard library, with the license texts of the toolchain in use."""
    rustc = str(Path(cargo).with_stem("rustc"))

    def ask(*args: str) -> str:
        return subprocess.run([rustc, *args], check=True, capture_output=True, encoding="utf-8").stdout.strip()

    version = ask("--version").split()[1]
    texts = Path(ask("--print", "sysroot")) / "share" / "doc" / "rust" / "licenses"
    mit = (texts / "MIT.txt").read_text(encoding="utf-8").replace("<year> <copyright holders>", "The Rust Project Contributors")
    return (f"Rust standard library {version} (MIT OR Apache-2.0)\n"
            "Copyright (c) The Rust Project Contributors\n"
            f"Source: https://github.com/rust-lang/rust/tree/{version}/library\n"
            "The library itself contains code of other projects; their notices are in the\n"
            "file RUST_LIBRARY_LICENSES.html next to this one. It also contains addr2line\n"
            "(Apache-2.0 OR MIT), https://github.com/gimli-rs/addr2line.\n"
            f"\n--- MIT ---\n{mit}\n--- Apache-2.0 ---\n{(texts / 'Apache-2.0.txt').read_text(encoding='utf-8')}")


def main() -> int:
    if len(sys.argv) < 5:
        sys.exit("usage: third_party_licenses.py REPO REF CARGO TARGET...")
    root, ref, cargo, targets = Path(sys.argv[1]).resolve(), sys.argv[2], sys.argv[3], sys.argv[4:]
    packages = {}
    for target in targets:
        packages.update(linked_packages(root, cargo, target))
    out = sys.stdout
    out.reconfigure(encoding="utf-8")
    out.write("Third-party software in Stabilis\n================================\n\n")
    out.write("Stabilis is licensed under GPL-3.0-or-later (see LICENSE). Source code of this\n"
              f"version: https://github.com/Crux93/stabilis/tree/{ref}\n\n"
              "It contains the following components, each under its own license.\n\n")
    openfx = root / "ofx" / "third_party" / "openfx" / "LICENSE"
    out.write(f"{RULE}\n{GYROFLOW}\n")
    out.write(f"{RULE}\n{rust_library(cargo)}\n")
    out.write(f"{RULE}\nOpenFX API headers 1.4 (BSD-3-Clause)\n"
              "Source: https://github.com/AcademySoftwareFoundation/openfx\n\n"
              f"{openfx.read_text(encoding='utf-8')}\n")
    if not all(target.endswith("-apple-darwin") for target in targets):  # macOS draws text with its own font
        font = root / "crates" / "ffi" / "fonts" / "LICENSE.txt"
        out.write(f"{RULE}\nInter Display font (OFL-1.1)\nSource: https://github.com/rsms/inter\n\n"
                  f"{font.read_text(encoding='utf-8')}\n")
    if any("-linux-" in target for target in targets):
        out.write(f"{RULE}\nGNU C++ library and libgcc (GPL-3.0-or-later WITH GCC-exception-3.1)\n"
                  "Source: https://gcc.gnu.org\n\nThe license is in the file LICENSE next to this one, the exception at\n"
                  "https://www.gnu.org/licenses/gcc-exception-3.1.html\n\n")
    for p in sorted(packages.values(), key=lambda p: (p["name"], p["version"])):
        out.write(f"{RULE}\n{p['name']} {p['version']} ({p.get('license') or 'see files'})\n")
        if p.get("authors"):
            out.write(f"Authors: {', '.join(p['authors'])}\n")
        if source_url(p):
            out.write(f"Source: {source_url(p)}\n")
        files = license_files(p["manifest_path"])
        if not files:
            out.write("(The crate ships no license file; its license is the standard text of the expression above.)\n")
        for f in files:
            out.write(f"\n--- {f.name} ---\n{f.read_text(encoding='utf-8', errors='replace')}\n")
        out.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
