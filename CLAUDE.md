# Stabilis: developer notes

Notes for people and AI assistants who work on the code. Stabilis is a video stabilizer for DaVinci Resolve (an OpenFX plugin) that works from the motion metadata the camera records. It reads XAVC files from Sony cameras; other brands may come later. It is used on macOS; the versions for Windows and Linux are test versions that nobody has run in Resolve yet (see "Windows and Linux").

Everything is in English: code, comments, commit messages, documentation and every text a user sees. User-facing texts use short, plain sentences and make no claim that was not measured.

If there is a `CLAUDE.local.md` next to this file, it holds notes for one machine and is not part of the repository.

## Layout

- `crates/core`: camera model interface, path solver, warp maps (brand-agnostic)
- `crates/sony`: reader of the `rtmd` metadata track (telemetry-parser at the git rev pinned in the root `Cargo.toml`), camera model and SteadyShot mode classifier
- `crates/ffi`: C ABI: staticlib for the OFX shell, cdylib for Python
- `crates/cli`: the `stabilis` binary: `probe`, `plan`, `render`
- `ofx/`: C++17 plugin shell (Obj-C++ and Metal on macOS; `shell/platform.cpp` holds what differs between the systems), the Resolve probe plugin (macOS), the out-of-host harness, `test/warp_test.cpp`, and `CMakeLists.txt` for Windows and Linux
- `resolve-scripts/Edit/`: Resolve menu scripts (`Stabilis - Stabilize Selected.py` builds the Fusion route, `Stabilis - Update Ranges.py` writes the timeline ranges)
- `resolve-integration/`: workflow integration that keeps the timeline ranges up to date, so that all pieces of a file get the same crop (Resolve Studio on macOS and Windows; Linux has no workflow integrations)
- `packaging/`: the installers, `macos/`, `windows/` (Inno Setup) and `linux/` (an archive with `install.sh`)
- `tools/gen-test-clips`, `eval/`: Python
- `docs/`: `guide.md` is the user guide; `testing-windows-linux.md` tells testers what to try and what to send; `how-it-works.md` explains the camera model, the path and the crop, with the accuracy measurements; `resolve-semantics.md` records what Resolve actually passes to a plugin, as measured with the probe plugin; `probe-testing.md` explains the probe

## Commands

- The build scripts call `~/.cargo/bin/cargo`. If `cargo` is not on the PATH, run `export PATH="$HOME/.cargo/bin:$PATH"` first.
- `cargo build`, `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt`
- Tests of the menu scripts, the workflow integration and the Linux installation scripts (none needs Resolve): `python3 resolve-scripts/test/test_update_ranges.py`, `node --test "resolve-integration/test/*.test.js"`, `packaging/linux/test/scripts_test.sh`
- Neither `cargo test` nor `cargo clippy` rebuilds `target/release/stabilis`: run `cargo build --release` before rendering with it.
- The Python tools need numpy, opencv-python-headless and ffmpeg. They do not use SciPy: its macOS wheels fail to load on macOS 27 (dyld `__thread_bss` error), so `eval/numerics.py` replaces what is needed.
- `stabilis probe <clips…>` (`--brief`, `--json`, `--csv-dir DIR`): what metadata a clip has and its inferred SteadyShot mode. `--dump-dir media/dump` writes the `DUMP.json` files that the scripts in `eval/` read.
- `stabilis plan <clips…>`: the crop and smoothing a clip would get, without rendering it
- `stabilis render CLIP OUT.mov`: the reference renderer (CPU, writes ProRes 422 HQ; reads 8- and 10-bit 4:2:0 and 4:2:2)
- Test clips: `python3 tools/gen-test-clips/gen_test_clips.py` → `media/test-clips/`. `gyro_clip.py OUT.mp4` in the same folder writes a clip with made-up gyro data and no picture, for the harness on a computer without footage.
- Probe plugin alone: `./ofx/probe/build.sh [--install]` (raw OpenFX C API, logs to `~/Library/Logs/Stabilis/probe.jsonl`). Decoder test: see `ofx/probe/decode_test.cpp`.
- Dev bundle (engine linked statically): `./ofx/dev/build.sh [--probe] [--install]` → `/Library/OFX/Plugins/StabilisProbe.ofx.bundle`, which has to be made writable once (docs/probe-testing.md). It has the icon from `ofx/shell/icon/`, in 16:9 because Resolve shows it like that in the Effects panel (after changing the SVG, draw the 640×360 PNG again). The square icon of the program is `docs/icon.svg`. It holds Stabilis alone, so the Effects panel shows one effect; `--probe` adds the three probe variants. Resolve loads it only at startup. Plugin log: `~/Library/Logs/Stabilis/stabilis.log`.
- Installer for macOS: `./packaging/macos/build.sh` → `dist/` (standalone universal `Stabilis.ofx.bundle` exporting only the two OFX entry points, ad-hoc signed, with LICENSE and THIRD_PARTY_LICENSES.txt; the menu scripts and the workflow integration for all users). The package is unsigned (no Developer ID). Never install it next to the dev bundle: both have the same plugin identifier. The x86_64 slice has never been run.
- Out-of-host check before installing: `ofx/harness/build.sh`, then `build/harness build/StabilisProbe.ofx.bundle/Contents/MacOS/StabilisProbe.ofx CLIP FRAME [FOCAL_MM]` must print PASS. It compares the CPU and Metal paths with the engine's exact map at several sizes and row strides, then checks the info strip, the red strip (a frame that is not in the file, a vertical timeline, a file that appears later), the row with the recorded focal length, and the crop for a clip of which ten frames are used (also at half speed, backwards, on the Fusion page, with a frame offset and with a changing speed; these cases are left out when FRAME is close to an end or to the middle of the file). It runs with a home folder of its own and prints where its log is. For a clip the engine refuses it prints "PASS (refused clip)"; with `HARNESS_MUST_STABILIZE=1` that is a failure. `HARNESS_BANNER=DIR` saves the strips as pictures.
- Windows and Linux: `cmake -S ofx -B BUILD [-A x64]`, `cmake --build BUILD [--config Release]` (options in brackets on Windows) → `Stabilis.ofx`, `harness` (CPU path only) and `warp_test`, which checks the fast warp of `warp_cpu.cpp` against the formula in `warp.h` and times a UHD frame. Installers: `packaging/windows/build.sh` (Git Bash), `packaging/linux/build.sh` (on Rocky Linux 8, for glibc 2.28). On a Mac only `cargo clippy --target x86_64-pc-windows-msvc` or `x86_64-unknown-linux-gnu` works. `.github/workflows/ports.yml` runs the tests, builds, installs, renders the clip of `gyro_clip.py` with the installed plugin and removes it, on both systems.
- Comparing renders: ffmpeg's `psnr` filter repeats the last frame of the shorter input, so trim both to the same length first. In ffmpeg 9 `-vsync` is gone (use `-fps_mode passthrough`).
- Checking a change to the reader (`crates/sony/src/frame.rs`): serialize `read_clip`'s `SonyClip` to JSON before and after on clips of several bodies and modes and one of half an hour, and compare; watch peak memory with `/usr/bin/time -l`.
- `crates/sony/tests/parity.rs` compares the Rust model with the Python one. It needs the clips named in the fixtures, so it is ignored by default.

## Clips

The notes and comments name the clips the measurements were made on by number. The footage is not in the repository.

| Clip | Camera, mode |
|---|---|
| 4938 | ZV-E1, Standard, handheld |
| 4940, 4944 | ZV-E1, Dynamic Active, handheld |
| 5106 | A7S III, Active, tripod, then handheld from frame 3100 |
| 5107 | A7S III, Active, handheld |
| 5108, 5109 | A7S III, Active, tripod; 5108 has 46 884 frames (31 minutes) |
| C2844 | A7S III, 4K 100p: no motion data |
| C5149 | A7S III, 50p, Standard, a 12 mm lens without electronic contacts |
| 3239 | A7C II, Active, 85 mm |
| 3895 | ZV-E1, Dynamic Active, zooms from 24 to 70 mm during the shot |

Never commit video. Generated media goes to `media/` (gitignored). Fixtures are small dumps of computed points only.

## Camera model (Python prototype, eval/)

- `eval/sony_model.py` is the reference camera model.
- Measured on ZV-E1 and A7S III (docs/how-it-works.md): gyro → camera axes diag(−1, −1, 1) for a gyro mounted "XYZ"; the forward mesh maps recorded → physical; IBIS shift nm / pitch, roll = z / 1000 degrees, shift undone before roll; metadata of frame n belongs to video frame n.
- The file records how the gyro is mounted: `mounting` in `crates/sony/src/model.rs` turns the string ("XyZ" on an A7C II) into a matrix that is applied before the per-body calibration. "XyZ" inverts one axis only, so the matrix has determinant −1. That is right: on A7C II clip 3239 it lowered the prediction error from 8.19 px to 1.03 px. Do not reject such strings.
- Lens stabilization: when the lens reports its position (the `LensOSS` group; its tick rate is tag 0xe415), the shift is subtracted from the IBIS shift, with Gyroflow's sign. No clip with such data was available, so this is not validated. A lens with OSS that reports nothing gets a hint in the info strip.
- The focal length of the lens curve is ignored, and the curve with it, when it differs by more than half from the lens tag.
- `eval/shake.py` tracks at 1920×1080; at 960×540 its rotation noise floor (~0.01°) hid real differences. Model fits: `eval/fit/` (README there), cached tracks in `media/fit/`.

## Path and crop

- The path (`crates/core/src/path.rs`) is a smoothed version of the recorded picture's own motion (`recorded_view`: where its centre points and how it is rolled, after everything the camera did). With no smoothing the output is the recorded framing.
- One zoom holds for the whole clip. Where the path needs more than `max_zoom`, smoothing is reduced around those frames only (levels of decreasing smoothing, eased in and out). The zoom exceeds `max_zoom` only if even the recorded framing of a used frame does not fit. Frames outside the used ranges never enlarge it: smoothing gives way around them, so nothing jumps in the middle of a shot when a frame just outside the ranges is shown.
- `stabilis plan` over all 300 clips with motion data at hand (28 Dec 2026): Active 240 clips, median zoom 1.037, 32 at the limit of 1.3; Dynamic Active 56 clips, median 1.300, 45 at the limit, smoothing reduced in a median of 15% of the frames. Predicted, not measured in renders.
- The output focal length is the recorded one of every frame × the zoom, so a zoom of the lens stays in the picture.

## Stabilization findings

Check any change to the model or the path on segments it was not fitted on.

- In Dynamic Active (ZV-E1 4944) the picture lacks about 85% of the pitch/yaw motion the metadata predicts at 8–12.5 Hz (the residual regresses on the whole prediction, every component with gain ≈ −0.85, so no single term is wrong). The path keeps the recorded picture's pitch/yaw above `PathParams::keep_above_hz` (`SteadyShotMode::keep_above_hz`: 4 Hz for Dynamic Active only). Roll is always stabilized fully.
- In Standard (ZV-E1 4938) and Active (A7S III 5106/5107) the model predicts pitch/yaw up to 12.5 Hz (coherence ≥ 0.96, residual 1–25% of the measured motion), so `keep_above_hz` is `None` there and for Off/Unknown; jitter is 2–5× lower than with the 4 Hz cutoff. Check a new mode or body with `eval/fit/bands.py` (residual/measured per band must stay below 1).
- Gyro calibration in `default_axes`: ZV-E1 roll axis scale 0.954 and IMU misalignment (0.008, 0.019, 0.024) rad, fitted on 4940/4944 (on Standard clip 4938 it lowers the residual's translation jitter by 11%, roll neutral). A7S III (`ILCE-7SM3`) yaw axis scale 0.95, fitted on 5106/5107: held-out jitter −3…−20%, sway +2%. It is an empirical fix: the A7S III model over-predicts fast motion by ~10% and under-predicts 0.15–1 Hz motion by 3–9% (likely parallax), so a pure axis scale cannot fit both. A roll scale and misalignment fit for the A7S III did not hold on held-out segments. The Python parity tests keep the uncalibrated axes on purpose. A focal-length correction the ZV-E1 fit also found did not hold on 4940 and is not used.
- Per-band weights instead of `keep_above_hz` (stabilize each band by its gain Re(S_mp)/S_pp, or a floor + the Gaussian cutoff) are a no-go (`eval/fit/weights.py`). The gain varies between segments more than it differs from the current curve (Dynamic Active 8–10 Hz: 0.16–0.72), so weights fitted on some segments lowered their residual by 6–19% but raised it on held-out ones; renders on held-out frames: jitter +3…+6% in Dynamic Active; in Active jitter −2…−18% but shake > 1 Hz up to +14% (gain weights) or jitter +7% on 5106 3750–4049 (floor). Even per-band weights fitted on the evaluated segment itself beat the current curve (the 4 Hz Gaussian stabilizes 71% at 4 Hz, 35% at 7 Hz) by only 2–7% in Dynamic Active (pooled over segments). Check any new path weighting on held-out segments with `weights.py` before porting it.
- Ruled out as jitter sources on this footage: camera translation (accelerometer: ~0.1 mm/frame), EIS window rounding (the integer steps are real), window scale/timing, IBIS roll unit (z/1000° is right), gyro/IBIS sample timing.

## Engine

- Caches (`crates/ffi`): the analysis (metadata read + camera model, seconds for a long file) per file version (path, size, mtime) and picture size, and the plans on top of it, both LRU (`memo.rs`); concurrent opens of one key wait for a single build. New ranges or settings only plan again. What all plans with the same smoothing share is kept with the analysis (`Paths` in path.rs), because every cut and trim asks for a new plan: 35-minute clip, 8 threads: 0.06–0.12 s instead of 0.1–1.9 s. A picture whose aspect differs from a file analysed before is refused without reading it again. Settings from the host are brought into range first (`StabilisParams::checked`).
- Errors (`stabilis_last_error`, `stabilis_last_error_code`): every message is a full sentence for the user, without the path. `STABILIS_ERROR_FILE` means that a later try may succeed (drive not connected yet): the plugin tries again after 3 s. `STABILIS_ERROR_SHAPE` gets its text from the plugin, because the way out depends on the page.
- Clips marked as rotated (vertical video) are refused: the model does not handle them.
- The engine plans with the file's own frame rate (rtmd sample durations); the host's `kOfxImageEffectPropFrameRate` is only a fallback. The log line "opened …" prints both.
- The reader asks telemetry-parser only for the tags it uses (`options()` in frame.rs): with every tag, reading 5108 (46 884 frames) peaked at 16 GB (measured in a standalone process; in the plugin this is Resolve's memory), now ~4 GB. telemetry-parser drops samples it cannot decode; `fill_gaps` puts placeholders (no motion data) in gaps between decoded samples, so a lost sample does not shift every later frame. `fill_fields` then takes single missing fields (imager, focal length, mesh…) from the nearest frame that has them. Only one file is read at a time.
- On Windows and Linux reading stops when less than 1 GB of memory is left, or after 40,000 samples with a full RAM (`crates/sony/src/memory.rs`; never run into for real, the limits are reasoned). The refusal is a `STABILIS_ERROR_FILE`; the engine reads the file again only when 1 GB more is free, at most every 30 s. Tables with an impossible count are dropped before telemetry-parser decodes them (`has_impossible_count`). A caught panic puts its message and place into the error text, so the log has them.
- Clips without motion data: A7S III in 4K 100p (C2844) records no 0xe4xx tags at all in any frame (no imager, IBIS, gyro or accelerometer group), only the lens group (focal length is there). Gyroflow's docs say the same of 4K 120 fps; S&Q clips lack them too. `SonyModel::new` checks for gyro data first and says so (`no_gyro`). We decided against image-based stabilization for such clips (no edge over Resolve's own stabilizer); the user is pointed to Inspector → Stabilization.
- Lenses without electronic contacts (manual, dumb adapters) record no lens data at all: no 0x8000 lens unit set, lens id 0xe502 = 0xffff, focal 0xe521 = 0xffffffff, no curve or mesh (C5149). The user enters the focal length (`focal_length` OFX parameter, `StabilisParams::focal_length_mm`, `SonyOptions::focal_length_mm`, `stabilis render --focal-length`); it is a fallback only, never overriding a recorded one, and part of the analysis cache key. Pinhole model then.
  - IBIS cannot give the focal length back: on C5149 it moved ±3–4 µm, uncorrelated with the gyro. A feature-track fit against the gyro (pinhole, rolling shutter, IBIS) read ≈14.5 mm for the 12 mm lens: +21%, likely parallax (riding between close trees), while the same fit read 55.9 mm on 4938 (lens records 53.3 mm, +5%). Such a fit is no substitute for the real focal length on moving-camera footage.
  - The render is not very sensitive to it: 11/12/14.5/19 mm give about the same shake and jitter (shake.py --border 0.25 at 12 mm: shake 9.05 → 6.04 px, jitter 4.86 → 3.14 px).

## Resolve/OFX facts that drive the design

Measurements and versions: docs/resolve-semantics.md.

- Resolve passes `OfxImageEffectPropSrcFilePath` (instance property), `OfxImageEffectPropSrcFrame` (render inArgs) and `OfxImageEffectPropResolvePage` (createInstance inArgs only). The SDK's C++ wrapper drops SrcFrame and ResolvePage, so the plugins use the raw C API. We keep our own definitions in `ofx/include/resolve_ext.h` because Resolve's header has no license.
- Metal: use the host queue and buffers only through `__bridge` under ARC. Never release the host queue and never wait on it. Declare InstanceSafe. Never set NoSpatialAwareness to true for a warp.
- Render blocks until analysis is ready. Never output a placeholder frame, because Resolve caches it.
- The CPU render path spreads rows over all cores with `platform::parallel_rows` (the plugin declares no host frame threading).
- Never store file paths or analysis results in OFX parameters (copied grades would carry them to other clips). One parameter only shows a result and is never read: `recorded_focal_length`, a text row that is set at the first render and put back to "not read yet" when an instance is created. `focal_length` is hidden (`kOfxParamPropSecret`) while the file records one. Resolve 21.2.2 accepts a new text from the render thread on the Edit and Fusion pages, and hiding a field on the Edit page (on Fusion a script cannot read whether a field is hidden). It answers a new value with `kOfxActionInstanceChanged` before `paramSetValue` returns: never set one while holding a lock.
- Fusion page: full source resolution, before Inspector transforms and retime; no ResolvePage and no SrcFrame; SrcFilePath only during render; OFX time = source frame relative to the clip's in-point; Metal buffers when declared.
- Fusion frame mapping: at render the Source clip's `kOfxImageEffectPropFrameRange` is `GlobalIn…GlobalOut+1` of MediaIn, so the plugin computes file frame = time − range start by itself (−2e9 means unknown). Fusion gives no effect or output frame range.
- Fusion expressions attach to an OFX parameter only if it is animatable (`kOfxParamPropAnimates` = 1); otherwise `SetExpression` silently does nothing. `comp.RenderStart/RenderEnd − MediaIn1.GlobalIn` are the clip's in/out as file frames.
- Never build a comp under `comp.Lock()` from a script: the Fusion page sees the tools, but Deliver and the Edit viewer render the clip without them. Connect MediaOut last. Resolve adds `AudioDisplay` tools ("Left", "Right") to comps opened on the Fusion page.
- Edit/Color pages, effects on clips: SrcFrame is the exact file frame (also for 50p/23.976 on 25p, speed changes, TC offsets); OFX time is not. For a freeze frame (speed 0%), and maybe for other items, Resolve passes the timeline frame as SrcFrame, together with a media file's path and a source range of about 1.5 million frames. The plugin refuses these (`is_file_frame`).
- Edit/Color pages: the picture is timeline-sized and arrives after the Inspector transform (no punch-ins on the same clip: use an Adjustment Clip). Resolve 21.1 passes no page name (createInstance inArgs is NULL). The engine refuses a picture whose aspect differs from the clip's by more than 1%.
- The used part of a clip: `getTimeBounds` of the timeline suite gives it in every render call, in OFX time. The shell passes it on as `StabilisUse`; `crates/ffi/src/used.rs` turns it into file frames. On Edit/Color the source range is the whole file at the clip's speed, so one step of time is `file frames / length of the range`. `SrcFrame` tells the direction, and whether the speed changes during the clip: then the used part is unknown and the crop is chosen for the whole file. One frame cannot always tell: every speed curve starts and ends like a constant speed. So near the ends of the file only usual speeds are believed (`has_usual_speed`), and the answer is kept for the session. If a used frame turns out to be outside the chosen part (`stabilis_covers`), the used part counts as unknown from then on, but the shell opens the clip again only after a pause or a jump of the playhead (`is_running`): a crop must never change during playback or a render.
- An effect sees only its own clip, so without the ranges file every piece of a shot gets its own crop. This is deliberate: joining the pieces seen so far would make the crop depend on what was played before. Handheld shots can jump at the cuts then (docs/how-it-works.md has numbers); the parameter `whole_file` ("Same zoom for the whole file") is the way out. The crop of the whole file is also taken when it needs at most 1% more zoom (`SAME_ZOOM`).
- Timeline ranges on Edit/Color: `~/Library/Application Support/Stabilis/ranges.json` (`{"version":1,"files":{path:{"ranges":[[first,last],…],"frames":length,"timelines":{"<project id>/<timeline id>":{"ranges":…,"timeline":name,"project":name,"seen":time}}}}}`, inclusive file frames; the folders on the other systems are in `ofx/shell/platform.h`; the top-level `ranges` is the union over the timelines, without one that uses more than 3/4 of the file; the engine reads only that `ranges`) is written by the workflow integration `resolve-integration/io.github.hocide.stabilis` (Electron, Studio only, not on Linux, polls every 3 s and on RenderStart, writes only on change; loads `WorkflowIntegration.node` from Resolve's Developer folder instead of shipping it) or by `resolve-scripts/Edit/Stabilis - Update Ranges.py`. Both follow the same rules, checked by the same cases in `resolve-integration/test/update-cases.json` (`node --test resolve-integration/test/ranges.test.js`, `python3 -m unittest discover -s resolve-scripts/test`). With range_start/end at −1 the engine (`crates/ffi/src/ranges.rs`) plans the crop over those ranges widened by 0.5 s, and adds the used part of the clip if they do not have it. A new version of the file is taken over only after 2 s without renders, so the crop never changes during a render. The plugin's SrcFilePath and the clip's "File Path" property are byte-identical, also with non-ASCII letters.
- When a clip cannot be stabilized, the plugin passes the picture through with a red strip across the top ("Stabilis: this clip is not stabilized" + the reason; `ofx/shell/banner.cpp`, CoreText; Metal: a blit after the copy; Windows and Linux: `banner_engine.cpp` with the font in `crates/ffi/fonts`). It also shows in Deliver renders, on purpose. Resolve 21 passes no Sequential/Interactive render status, so preview and Deliver cannot be told apart. The parameter "Show clip info on the picture" draws a dark strip with `stabilis_describe` in the same way.
- A Deliver render through the plugin matches `stabilis render` frame for frame; the 40.6 dB luma PSNR between them is the Resolve-vs-ffmpeg decode/encode floor (same without any effect).
- Since Resolve 21.1 Python menu scripts and workflow integrations exist only in Resolve Studio. The plugin has been tested in Studio 21.1 to 21.2 on Apple Silicon only.

## Windows and Linux

What Resolve does there comes from reports of others, not from our measurements. The first users are the test: the log has to tell what we cannot see.

- **The plugin must stay in memory.** The engine's worker threads (rayon) never end. If the host unloads the plugin after a render, they run in code that is gone, and Resolve crashes; Gyroflow has an open report of this kind on Windows. `platform::stay_loaded` pins the module on Windows, the linker flag `-z nodelete` does it on Linux. Keep both.
- **One failed load hides the plugin for good.** Resolve notes it in `OFXPluginCacheV2.xml` (Windows `%APPDATA%\Blackmagic Design\DaVinci Resolve\Support\`, Linux `~/.local/share/DaVinciResolve/configs/`) and does not try the plugin again, not even a newer version, until the user switches it on under Preferences > System > Video Plugins or the file is gone. On Linux a helper (`/opt/resolve/bin/OFXLoader`) loads every plugin first, and a crash when it exits counts as a failure too. So the build scripts refuse a plugin that exports more than the two entry points, needs a C++ runtime from outside or, on Linux, a glibc newer than 2.28. The installers leave the file alone; their texts and the guide say what to do.
- Rendering is on the processor only. A plugin that declares no GPU support gets float RGBA in plain memory. For UHD the warp takes about 70 ms (Linux) and 126 ms (Windows) on GitHub's machines; Resolve's copies to and from the graphics card come on top.
- Not confirmed: that Resolve on Linux fills SrcFilePath and SrcFrame. Without them the plugin finds no file; the log then says "no source file path from the host".
- The free edition on Linux does not decode H.264 and H.265, so Linux means Studio.
- The download buttons lead to `Stabilis.pkg`, `Stabilis-Windows.exe` and `Stabilis-Linux.tar.gz` of the latest release; `release.yml` attaches them under these names.

## Licensing and names

- GPL-3.0-or-later, with an SPDX header in every source file. When porting Gyroflow code (GPL-3.0), name the source file and commit in a comment.
- We do not reverse engineer camera makers' software. What Stabilis knows about the metadata comes from two open-source projects, telemetry-parser and Gyroflow, and from our own measurements on clips. Other stabilizers are only used to compare the finished picture.
- The names of the plugin, the installer, the settings and the installed files, and the plugin identifiers, must not contain "Sony" or "Catalyst" (they are trademarks). Saying that a clip or a crate is about Sony cameras is fine. The plugin identifier `io.github.hocide.stabilis` is frozen, because projects refer to it; the probe is `io.github.hocide.stabilis.probe`.
