# The Resolve probe plugin

The probe is an OpenFX plugin that does not process the picture. It logs everything DaVinci Resolve passes to an effect and reads the barcode of synthetic test clips, so the frame Resolve reports can be compared with the frame it really delivered. The rules Stabilis uses for time and geometry come from these measurements. The results are in [resolve-semantics.md](resolve-semantics.md).

You need the probe only to develop Stabilis or another OpenFX plugin, or to check a new version of Resolve. Editors do not need it.

## Variants

Effects → Open FX → Filters shows three versions in the group Stabilis:

| Name | What it does |
|---|---|
| Stabilis Probe (CPU) | gets the picture in main memory, reads the barcode and draws the result on the picture |
| Stabilis Probe (Metal) | declares Metal support; if Resolve provides GPU buffers, it only copies the picture and logs what it got |
| Stabilis Probe (Metal, fully safe) | the same, but allows Resolve to render several frames at once |

Type the name of the test case into the **Tag** field, for example `Color, 50p on 25p`. The tag is written to the log line of every render.

## What the picture shows (CPU variant)

```
? T12.000          page (E = Edit, C = Color, F = Fusion) and OFX time
S300 D300 K4       S = frame number from Resolve (SrcFrame), D = frame read from the barcode,
                   K = visible corner targets (4 = the whole frame)
```

- The page is `?` when Resolve does not pass its name. In Resolve 21.1 that was always the case.
- `S-` means that Resolve passed no `SrcFrame`, as on the Fusion page.
- `D-` means that the barcode could not be read, for example because of a zoom in the Inspector.
- `K` below 4 means that part of the frame is cut off.

## The log

Every action is one JSON line in `~/Library/Logs/Stabilis/probe.jsonl`: the source file path, time, `SrcFrame`, render scale, image sizes, Metal flags and the decoded barcode. This command summarizes the last session of Resolve per test case; `--all` adds the earlier sessions:

```bash
python3 eval/probe_report.py
```

The log contains the full paths of the clips you used. Check it before you share it.

## Building and installing

You need the Xcode command line tools. Do this once, in Terminal, with an administrator password, because the plugin folder belongs to the system:

```bash
sudo mkdir -p /Library/OFX/Plugins/StabilisProbe.ofx.bundle && sudo chown -R "$USER" /Library/OFX/Plugins/StabilisProbe.ofx.bundle
```

After that, every new version is built and installed without a password:

```bash
./ofx/probe/build.sh --install
```

Restart Resolve after every install. It loads plugins only at startup.

The development build of Stabilis uses the same folder, so one replaces the other:

| Command | What it installs |
|---|---|
| `./ofx/probe/build.sh --install` | the probe alone |
| `./ofx/dev/build.sh --install` | Stabilis alone |
| `./ofx/dev/build.sh --probe --install` | Stabilis and the probe |

The Stabilis builds also need Rust (see [CONTRIBUTING.md](../CONTRIBUTING.md#building)). Do not keep a development build of Stabilis and the version from the installer (`/Library/OFX/Plugins/Stabilis.ofx.bundle`) on one Mac: both have the same plugin identifier.

To remove the probe or the development build, delete `/Library/OFX/Plugins/StabilisProbe.ofx.bundle` and restart Resolve.

## Test clips

```bash
python3 tools/gen-test-clips/gen_test_clips.py
```

This needs Python with NumPy, and ffmpeg. It writes UHD clips at 23.976, 25, 29.97, 50, 59.94 and 100 fps, an HD clip at 25 fps and a UHD clip that starts at timecode 10:00:00:00 to `media/test-clips/`. Every frame has a barcode with its own number and a target in each corner.

The barcode decoder can be tested without Resolve; see `ofx/probe/decode_test.cpp`.
