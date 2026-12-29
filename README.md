<h1><img src="docs/icon.svg" width="56" height="56" align="absmiddle" alt=""> Stabilis</h1>

**Free video stabilization for DaVinci Resolve on the Mac, with test versions for Windows and Linux. It uses the gyro data that Sony cameras save in their clips.**

<p align="center">
  <a href="https://github.com/Crux93/stabilis/releases/latest/download/Stabilis.pkg"><img src="docs/buttons/download-macos.svg" width="264" height="84" alt="Download Stabilis for macOS, free"></a>
  <a href="https://github.com/Crux93/stabilis/releases/latest/download/Stabilis-Windows.exe"><img src="docs/buttons/download-windows.svg" width="264" height="84" alt="Download Stabilis for Windows, free test version"></a>
  <a href="https://github.com/Crux93/stabilis/releases/latest/download/Stabilis-Linux.tar.gz"><img src="docs/buttons/download-linux.svg" width="264" height="84" alt="Download Stabilis for Linux, free test version"></a>
</p>
<p align="center">
  Nobody has tried the Windows and Linux versions in Resolve yet. <a href="#windows-and-linux-please-help-to-test">Please help to test them</a>.
</p>
<p align="center">
  <a href="#install">How to install</a> · <a href="docs/guide.md">Guide</a> · <a href="#problems-and-ideas">Problems and ideas</a> · <a href="https://github.com/Crux93/stabilis/releases">All versions</a>
</p>

Many Sony cameras record how they moved: the gyro, the position of the sensor, the part of the sensor that was read, and the lens. Stabilis reads this data straight from your original file and steadies the picture inside Resolve. There is nothing to export and nothing to track.

![Chart: the picture of a handheld clip jumps up and down by hundreds of pixels; with Stabilis it follows a smooth curve](docs/movement.svg)

> Stabilis is young. It was tested with three cameras, on one Mac. Please try it on copies of your projects first, and [tell us how it works with your camera](https://github.com/Crux93/stabilis/issues/new?template=camera-report.yml).

## What it does

- **Steadies shake and roll** with one setting that matters: Smoothing.
- **Corrects rolling shutter** along the way, because it knows when each row of the picture was read.
- **Keeps one crop for the whole clip.** The picture does not zoom in and out while it plays. You set the largest crop you accept. Where that is not enough, smoothing is reduced for that moment only.
- **Crops for the part you use.** It looks at which part of a clip is on the timeline, so a bump before the first cut does not cost you picture.
- **Works on the Edit, Color and Fusion pages.** On the Mac it runs on the GPU, on Windows and Linux on the processor (CPU).
- **Tells you when it cannot work.** A red strip on the picture says why, instead of a clip that quietly stays shaky.
- **Stays on your computer.** Stabilis does not connect to the internet.

## What you need

- DaVinci Resolve **21.1 or newer** from the [Blackmagic Design website](https://www.blackmagicdesign.com/products/davinciresolve). Stabilis was tested in Resolve **Studio**. The free edition should run the effect, but not the Stabilis window and the scripts, and it is untested. The Mac App Store edition is untested too.
- One of these systems:
  - **macOS** 15 or newer on a Mac with Apple silicon, because Resolve 21.1 needs it. On Intel Macs only the automatic tests have run; nobody has tried it in Resolve there.
  - **Windows** 10 or 11, 64-bit. Test version.
  - **Linux** on a 64-bit Intel or AMD processor with glibc 2.28 or newer, such as Rocky Linux 8 or Ubuntu 20.04 and newer. Test version. You need Resolve **Studio** there, because the free edition for Linux does not open the H.264 and H.265 files of these cameras.
- **Original files** from the camera. Proxies and converted copies have no gyro data.

## Install

Save your work and quit DaVinci Resolve first.

**macOS**

1. **[Download Stabilis.pkg](https://github.com/Crux93/stabilis/releases/latest/download/Stabilis.pkg)** and open it. The first time, macOS says that it cannot check the file: click **Done**.
2. Open **System Settings > Privacy & Security**, scroll down to the message about Stabilis and click **Open Anyway**.
3. Follow the installer, then start Resolve.

**Windows** (test version)

1. **[Download Stabilis-Windows.exe](https://github.com/Crux93/stabilis/releases/latest/download/Stabilis-Windows.exe)** and open it. If you see "Windows protected your PC", click **More info > Run anyway**.
2. Follow the installer, then start Resolve.

On a computer where Smart App Control is on, Windows 11 can [block Stabilis](docs/guide.md#if-windows-blocks-stabilis).

**Linux** (test version)

1. **[Download Stabilis-Linux.tar.gz](https://github.com/Crux93/stabilis/releases/latest/download/Stabilis-Linux.tar.gz)** and unpack it.
2. Open a terminal in the unpacked folder and run `./install.sh`. Then start Resolve.

macOS and Windows ask because the installers have no paid signature. The [release page](https://github.com/Crux93/stabilis/releases/latest) shows checksums, so you can [check your download](docs/guide.md#check-the-download).

To update, install the new version the same way. [How to uninstall](docs/guide.md#uninstall)

## Windows and Linux: please help to test

These versions are new. GitHub's machines build and test them without Resolve: a made-up clip is stabilized, and the picture agrees with the engine to 0.03 pixels. We cannot run Resolve on Windows or Linux ourselves, so **you may be the first person who tries it**. Use a copy of your project.

- They work on the processor, not on the graphics card. 4K will probably play slower than real time. [Two things help](docs/guide.md#slow-playback-on-windows-and-linux): Resolve's render cache, or a 1920×1080 timeline while you edit.
- On Linux there is no Stabilis window, because Resolve does not offer it there. A script does the same job.

[What to try](docs/testing-windows-linux.md) is a short list. Please tell us the result, good or bad:

<p align="center">
  <a href="https://github.com/Crux93/stabilis/issues/new?template=test-report.yml"><img src="docs/buttons/test.svg" width="302" height="46" alt="Report a Windows or Linux test"></a>
</p>

## Use

1. On the **Edit** page open **Effects > Open FX > Filters** and drag **Stabilis** onto a clip. On the Color page, add it as a node.
2. Play the clip. If you want it steadier, raise **Smoothing** in the Inspector.

**Did you cut one shot into several pieces?** Every piece gets the crop it needs. In a handheld shot the size of the picture can then change at a cut. If you see that, switch on **Same zoom for the whole file** in the Inspector for every piece. Resolve Studio has [a way that can need less crop](docs/guide.md#the-same-crop-for-all-pieces-of-a-shot).

Three rules keep the result right:

- **Do not zoom or move the same clip in the Inspector.** Resolve does that before the effect sees the picture. Put an Adjustment Clip above it and zoom there.
- **The timeline must have the shape of the clip**, for example 16:9. The resolution does not matter. For vertical timelines there is [a way through Fusion](docs/guide.md#vertical-timelines-and-punch-ins-the-fusion-way).
- **Put the effect on the camera clip itself.** On a compound clip it does nothing, without a warning.

| Setting | What it does | Default |
|---|---|---|
| Smoothing (s) | How long the movement is averaged over. Higher is steadier and may need more crop | 0.5 |
| Max zoom | The largest crop you accept: 1.3 means 30% | 1.3 |
| Same zoom for the whole file | For a shot that you cut into pieces: all pieces get the same crop | off |
| Focal length | Not a setting: shows the focal length read from the file, for example 35 mm, or 20–25 mm if you zoomed | |
| Lens focal length (mm) | Only for lenses that do not report it, such as manual lenses. It has no effect when the file has the focal length, and is then hidden on the Edit page | 0 |
| Show clip info on the picture | Shows camera, lens, SteadyShot mode and the chosen zoom | off |

The [guide](docs/guide.md) explains everything else.

## Cameras

| Camera | SteadyShot | What was tested |
|---|---|---|
| ZV-E1 | Dynamic Active | in Resolve, and measured |
| ZV-E1 | Standard | measured on one short clip |
| A7S III | Active | in Resolve, and measured |
| A7S III | Standard | measured on one clip with a manual lens |
| A7C II | Active | measured on one clip |

Other Sony cameras that record gyro data should open, but **nobody has tested them**. Gyroflow's [camera list](https://docs.gyroflow.xyz/app/getting-started/supported-cameras/sony) is a good guide to which ones do. Your [camera report](https://github.com/Crux93/stabilis/issues/new?template=camera-report.yml) helps, also when everything works.

**These clips cannot be stabilized this way,** because the camera leaves the gyro data out:

- S&Q (slow and quick motion), seen on the A7S III,
- 4K at 100p (seen on the A7S III) and 120p (according to Gyroflow),
- all clips from older cameras. Gyroflow lists the A7R IV, A9 II, A6500 and A6600.

Clips that are marked as rotated (vertical video) are not supported yet.

**Tip for filming:** if your lens has its own optical stabilization (OSS), switch it off. Some lenses do not record what they did, and then the data does not match the picture.

## How well does it work?

Five clips, one of them measured in two parts. They were rendered with version 0.2.0 and the default settings. The numbers are pixels of the 4K original. The chart at the top shows the third row.

| Shot | Crop | Shake | Jitter between frames |
|---|---|---|---|
| A7S III, Active, 16–25 mm, calm | 1.06 | 1.0 → 0.5 px | 0.6 → 0.2 px |
| A7S III, Active, 16–25 mm, strong shake | 1.30 (limit) | 35 → 19 px | 10 → 4 px |
| A7S III, Active, 35 mm | 1.30 (limit) | 20 → 5 px | 7 → 1 px |
| A7C II, Active, 85 mm, very strong shake | 1.30 (limit) | 39 → 18 px | 15 → 4 px |
| ZV-E1, Dynamic Active, zoom moved while filming | 1.30 (limit) | 31 → 9 px | 20 → 12 px |
| ZV-E1, Dynamic Active, later in the same clip | 1.17 | 19 → 5 px | 8 → 4 px |

Shake is movement faster than once per second, and a crop does not count. These are our own measurements; [how it works](docs/how-it-works.md#measured-accuracy) describes the method and what did not work. Stabilis corrects how the camera turned. It cannot undo motion blur or the bobbing of your steps.

## Problems and ideas

If a clip stays shaky, read the red strip on the picture first: it names the cause. Then look at [the guide](docs/guide.md#when-something-does-not-work).

Does that not help, or do you have an idea? Each button opens a short form. You need a free GitHub account, and what you write is public.

<p align="center">
  <a href="https://github.com/Crux93/stabilis/issues/new?template=bug.yml"><img src="docs/buttons/problem.svg" width="194" height="46" alt="Report a problem"></a>
  <a href="https://github.com/Crux93/stabilis/issues/new?template=idea.yml"><img src="docs/buttons/idea.svg" width="184" height="46" alt="Suggest an idea"></a>
  <a href="https://github.com/Crux93/stabilis/issues/new?template=camera-report.yml"><img src="docs/buttons/camera.svg" width="212" height="46" alt="Report your camera"></a>
</p>

## For developers

The engine is written in Rust, the plugin in C++, with Metal on the Mac. [CONTRIBUTING.md](CONTRIBUTING.md) explains how to build and test it, and [docs/how-it-works.md](docs/how-it-works.md) explains the method. There is also a command-line renderer.

## License and credits

Stabilis is free software under the [GNU GPL, version 3 or later](LICENSE). It comes without any warranty.

- The camera model follows the Sony support in [Gyroflow](https://github.com/gyroflow/gyroflow) (GPL-3.0), and parts of the code are derived from it. If you need more cameras, more formats, or a proven version for Windows or Linux, try Gyroflow.
- The gyro data is read with [telemetry-parser](https://github.com/AdrianEddy/telemetry-parser) by Adrian, who also writes Gyroflow.
- The plugin uses the [OpenFX](https://openeffects.org) headers.

Stabilis is not affiliated with or endorsed by Sony or Blackmagic Design. Sony and SteadyShot are trademarks of Sony Group Corporation. DaVinci Resolve is a trademark of Blackmagic Design.
