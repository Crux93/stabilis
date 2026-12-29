# Contributing to Stabilis

You do not have to write code to help. A [camera report](https://github.com/Crux93/stabilis/issues/new?template=camera-report.yml) is just as useful, because only a few cameras have been tested. With Resolve on Windows or Linux you can help most: [test the versions](docs/testing-windows-linux.md) that nobody has tried yet. For a problem, use the [bug form](https://github.com/Crux93/stabilis/issues/new?template=bug.yml).

The rest of this page is for people who want to change the code. Before a large change, please open an issue first, so that we can agree on the direction. [CLAUDE.md](CLAUDE.md) holds the detailed notes: what was measured, what was tried and did not work, and what Resolve really does. [docs/how-it-works.md](docs/how-it-works.md) explains the method.

## Layout

| Path | Contents |
|---|---|
| `crates/core` | Camera model interface, path solver, warp maps. Knows nothing about camera brands |
| `crates/sony` | Reader of the motion metadata in clips from Sony cameras, their camera model, SteadyShot mode detection |
| `crates/ffi` | C interface of the engine, used by the plugin |
| `crates/cli` | `stabilis` command line: `probe` shows a clip's metadata, `plan` its crop, `render` is the reference renderer |
| `ofx/shell` | The OpenFX plugin: C++, on macOS also Objective-C++ and Metal. `platform.cpp` holds what differs between the systems |
| `ofx/CMakeLists.txt` | Builds the plugin and its tests for Windows and Linux |
| `ofx/dev` | Development build of the plugin for macOS |
| `ofx/harness` | Runs the plugin without Resolve and checks its output |
| `ofx/test` | Test of the correction on the processor |
| `ofx/probe` | Test plugin that records what Resolve passes to an effect |
| `ofx/third_party/openfx` | OpenFX headers |
| `resolve-integration/` | Workflow integration that tells the effect which parts of each clip are on the timeline (Resolve Studio on macOS and Windows) |
| `resolve-scripts/` | Scripts for Resolve's Workspace > Scripts menu (Resolve Studio) |
| `packaging/` | The installers: `macos`, `windows`, `linux` |
| `eval/`, `tools/` | Python: reference camera model, measurements, test clips |
| `docs/` | User guide, how it works, notes on Resolve |

## Building

You need Rust from [rustup.rs](https://rustup.rs). The Rust version is pinned in `rust-toolchain.toml`; rustup installs it by itself. For the plugin you also need:

- **macOS:** the Xcode command line tools (`xcode-select --install`).
- **Windows:** Visual Studio, or its build tools, with C++ and CMake. The scripts run in Git Bash.
- **Linux:** a C++17 compiler and CMake 3.20 or newer.

```bash
cargo build --release
target/release/stabilis probe CLIP.MP4
```

## Tests

These checks run for every pull request on macOS, Windows and Linux, together with a build of the installers:

```bash
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
node --test "resolve-integration/test/*.test.js" "packaging/macos/test/*.test.js"
python3 -m unittest discover -s resolve-scripts/test
packaging/linux/test/scripts_test.sh
```

They need no footage. Some of them run on one system only; the files in `.github/workflows` show which. The JavaScript tests need Node.js 22 or newer. The tests in `crates/sony/tests/parity.rs` compare the Rust camera model with the Python one. They need the clips the model was measured on, so they are skipped by default.

## Trying the plugin

First check it without Resolve. The harness loads the plugin, renders one frame on the CPU and, on macOS, with Metal, and compares the result with the engine's exact one. On macOS:

```bash
ofx/dev/build.sh
ofx/harness/build.sh
build/harness build/StabilisProbe.ofx.bundle/Contents/MacOS/StabilisProbe.ofx CLIP.MP4 100
```

On Linux:

```bash
cmake -S ofx -B build/cmake
cmake --build build/cmake --parallel
build/cmake/warp_test
build/cmake/harness build/cmake/Stabilis.ofx CLIP.MP4 100
```

On Windows add `-A x64` to the first command and `--config Release` to the second. The files are then in `build/cmake/Release`. `warp_test` checks the fast correction against the plain formula and shows the time for a UHD frame.

It has to print `PASS`. `100` is the frame number. If the lens of the clip records no focal length, add it in millimetres at the end. For a clip that cannot be stabilized, the harness checks the red strip and prints `PASS (refused clip)`; with `HARNESS_MUST_STABILIZE=1` in the environment that is a failure. No footage at hand? `python3 tools/gen-test-clips/gyro_clip.py gyro.mp4` writes a clip of 100 frames with made-up gyro data and no picture.

Then try it in Resolve. On macOS [docs/probe-testing.md](docs/probe-testing.md) explains how to prepare the plugin folder once. After that, `ofx/dev/build.sh --install` copies the plugin there. Resolve loads plugins only when it starts. On Windows and Linux build the installer and use it.

Do not install the development build next to the one from the installer: both are the same effect to Resolve.

## Building the installers

| System | Command | Result in `dist/` |
|---|---|---|
| macOS | `packaging/macos/build.sh` | `Stabilis-<version>.pkg` |
| Windows, with Inno Setup 6.3 or newer | `packaging/windows/build.sh` | `Stabilis-<version>-Windows.exe` |
| Linux | `packaging/linux/build.sh` | `Stabilis-<version>-Linux.tar.gz` |

Each script also writes a SHA-256 checksum. The version comes from `Cargo.toml`. Build the Linux version on Rocky Linux 8, as `.github/workflows/ports.yml` does: a plugin built on a newer system would not run on an older one, and the script refuses it. The scripts refuse a working tree with uncommitted changes, because a published package has to match its source. For a test build use `--dirty`.

The installers are not signed, so macOS and Windows ask the user to confirm opening them. To sign and notarize the package for macOS with an Apple Developer ID, set these variables:

| Variable | Value |
|---|---|
| `APP_IDENTITY` | Name of your "Developer ID Application" certificate |
| `INSTALLER_IDENTITY` | Name of your "Developer ID Installer" certificate |
| `NOTARY_PROFILE` | Profile name you stored with `xcrun notarytool store-credentials` |

To make a release:

1. Set the version in `Cargo.toml`, run `cargo build`, and add a section for the version to `CHANGELOG.md`. Commit both, together with `Cargo.lock`.
2. Tag that commit `v<version>` and push the tag, if possible before the commit is on `main`. GitHub Actions builds and tests the installers for the three systems and attaches them to a draft release.
3. Install the package from the draft on a Mac and try it in Resolve. Then bring the commit to `main` and publish the draft right after that: the README and the guide on `main` describe the published version, and the release notes link to them. The download buttons lead to `Stabilis.pkg`, `Stabilis-Windows.exe` and `Stabilis-Linux.tar.gz` of the latest release, so every release needs all three.

## Adding a camera

1. Run `stabilis probe CLIP.MP4` on an original file from the camera. It must report gyro data. Note the camera model name, the gyro orientation and the SteadyShot mode it detects.
2. Render the clip with `stabilis render CLIP.MP4 out.mov` and compare it with the original. The renderer needs ffmpeg. If fast shake gets worse, or the picture moves against the camera, the axes or the timing are wrong for this camera.
3. The orientation of the gyro is recorded in the file. `default_axes` in `crates/sony/src/model.rs` turns it into the axes of the picture and holds the calibration of single cameras. Add a calibration only if it also helps on clips it was not fitted on. The tools for this are in [eval/fit](eval/fit/README.md).
4. Check every SteadyShot mode separately. In Dynamic Active the camera already removes part of the fast motion, so the effect must not remove it again (`keep_above_hz` in `crates/sony/src/summary.rs`).
5. In the pull request, say which camera, lens, mode, resolution and frame rate you tested, and what you measured.

## Rules

- **No footage in the repository**, not even short clips. Test fixtures are small files with computed numbers. Put a link to a clip in the pull request if you may share it.
- **No reverse engineering of camera makers' software.** Do not disassemble or decompile it, and do not send code or tables taken from it. You may use the metadata in the files, published documents, open source code and your own measurements.
- **Name the origin of ported code.** Write the project, file, commit, license and copyright line in a comment, and add them to `packaging/third_party_licenses.py`. The license must be compatible with GPL-3.0-or-later.
- **License header.** Every source file starts with `SPDX-License-Identifier: GPL-3.0-or-later`. By sending a contribution you agree to publish it under this license.
- **Names.** Do not use names of camera makers or their products in the names of plugins, installers, settings or installed files.
- **Plain English** in everything a user reads: short sentences, and no claim that was not measured.
- **Privacy.** No private paths, names or project titles in code, comments, logs or test files.
