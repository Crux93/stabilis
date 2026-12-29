# Stabilis guide

Contents: [install](#install) · [first clip](#first-clip) · [rules](#rules-for-a-correct-picture) · [settings](#settings) · [crop only for the used parts](#crop-only-for-the-parts-you-use) · [Fusion way](#vertical-timelines-and-punch-ins-the-fusion-way) · [filming](#filming-for-stabilis) · [slow playback](#slow-playback-on-windows-and-linux) · [when something does not work](#when-something-does-not-work) · [update](#update) · [uninstall](#uninstall)

## Install

You need DaVinci Resolve 21.1 or newer from the [Blackmagic Design website](https://www.blackmagicdesign.com/products/davinciresolve). Save your work and quit Resolve before you install. It looks for new plugins only when it starts.

The versions for **Windows and Linux are test versions**: they were built and tested without Resolve, and nobody has tried them in Resolve yet. Use a copy of your project. [What to try, and what to tell us](testing-windows-linux.md).

Older versions are on the [releases page](https://github.com/Hocide/stabilis/releases).

### macOS

You need a Mac with Apple silicon and macOS 15 or newer. A later version of Resolve may ask for a newer macOS.

1. [Download Stabilis.pkg](https://github.com/Hocide/stabilis/releases/latest/download/Stabilis.pkg).
2. Open the downloaded file and follow the installer. It asks for the password of your Mac, because Resolve's plugins are in a folder for all users.
3. Start Resolve.

### If macOS blocks the installer

The installer has no paid Apple signature, so macOS stops it the first time.

1. In the warning click **Done**, not Move to Trash.
2. Open **System Settings > Privacy & Security** and scroll down to **Security**.
3. Next to the message about Stabilis click **Open Anyway** and confirm with your password.

The button is there for about an hour after the warning. If you do not see it, open the installer once more. On a Mac that a company manages, the button may be missing.

### Windows

You need 64-bit Windows 10 or 11.

1. [Download Stabilis-Windows.exe](https://github.com/Hocide/stabilis/releases/latest/download/Stabilis-Windows.exe).
2. Open the downloaded file and allow it to make changes to your device. Resolve's plugins are in a folder for all users, so you need the rights of an administrator.
3. Follow the installer, then start Resolve.

### If Windows blocks Stabilis

The installer has no paid signature, so Windows does not know it.

- **The browser keeps the file back.** Choose to keep it in the list of downloads.
- **"Windows protected your PC".** Click **More info**, then **Run anyway**. On a computer that a company manages, this may be switched off.
- **Smart App Control blocks it.** This is a protection of Windows 11 that is on only on some computers: see **Windows Security > App & browser control**. It can block the installer, and also the effect after the installation. Windows allows no exception for a single program. We do not advise you to switch this protection off. Stabilis may then not work on that computer.

### Linux

You need DaVinci Resolve **Studio**: the free edition for Linux does not open the H.264 and H.265 files of these cameras. The computer needs a 64-bit Intel or AMD processor and glibc 2.28 or newer. Rocky Linux 8, Ubuntu 20.04 and newer versions of both have it.

1. [Download Stabilis-Linux.tar.gz](https://github.com/Hocide/stabilis/releases/latest/download/Stabilis-Linux.tar.gz).
2. Open a terminal in the folder with the downloaded file and run these commands. `install.sh` asks for your password if the effect has to go into a system folder.

   ```bash
   tar -xzf Stabilis-Linux.tar.gz
   cd Stabilis-*-Linux
   ./install.sh
   ```

3. Start Resolve.

`./install.sh --help` shows which files go where.

### Check the download

The release page shows a SHA-256 checksum for every file. The long number you get has to be the same. Capital or small letters make no difference.

- **macOS:** open Terminal, type `shasum -a 256` and a space, drag the downloaded file into the window and press Return.
- **Windows:** open PowerShell in the folder with the file and run `Get-FileHash Stabilis-Windows.exe`.
- **Linux:** run `sha256sum Stabilis-Linux.tar.gz`.

## First clip

1. On the **Edit** page open **Effects > Open FX > Filters** and find **Stabilis**. Drag it onto a clip.
2. Play the clip. The settings are in the Inspector, under **Effects**.

If you cut one shot into several pieces, also read about [the same crop for all pieces](#the-same-crop-for-all-pieces-of-a-shot).

On the **Color** page drag Stabilis from the Effects panel onto a node, or onto an empty place in the node graph and connect it. Before or after your colour nodes makes no difference to the movement.

The first frame can take a few seconds when the file is long, because Stabilis reads the motion data of the whole file. After that it is fast.

To use it on many clips, copy one clip and choose **Paste Attributes** with the effect on the others. Every clip is read from its own file.

## Rules for a correct picture

**1. Do not zoom, move or rotate the same clip in the Inspector.** On the Edit and Color pages Resolve does this before Stabilis sees the picture, and it does not tell Stabilis. The correction would then be too large or in the wrong place. Put an **Adjustment Clip** above the clip and zoom there, or use [the Fusion way](#vertical-timelines-and-punch-ins-the-fusion-way).

**2. The timeline must have the shape of the clip,** for example 16:9 for 16:9 clips. The resolution does not matter: a UHD clip on an HD timeline is fine. This needs Resolve's normal scaling, **Scale entire image to fit** (Project Settings > Image Scaling). With **Center crop with no resizing** the correction is wrong. On a timeline of another shape you see a red strip.

**3. Put Stabilis on the camera clip itself.** On an Adjustment Clip, a compound clip, a multicam clip or the whole timeline, Resolve does not say which frame of which file is shown, so Stabilis leaves the picture as it is. Do not count on a red strip there: on compound and multicam clips there is none. It is the same with a **freeze frame** (speed 0%). To freeze a stabilized picture, make a compound clip of the stabilized clip first and freeze the compound clip.

**4. Use the original files from the camera.** Proxies from the camera, converted copies and exports have no gyro data. Stabilis reads the source file of the clip, so its drive must be connected, also when you render. Resolve's own proxies and optimized media have not been tested.

**5. Switch off Resolve's own stabilizer** (Inspector > Stabilization) on the same clip, for the same reason as rule 1.

## Settings

| Setting | What it does |
|---|---|
| **Smoothing (s)** | How long the movement of the camera is averaged over. Higher is steadier. Fast shake goes first; slow pans stay. 0 leaves the camera's own movement and corrects only rolling shutter and the lens. Default: 0.5 |
| **Max zoom** | The largest magnification allowed to hide the moving edges. 1.3 means 30%. Stabilis uses only as much as the clip needs. If even this is not enough, smoothing is reduced for that moment. It is exceeded only when correcting rolling shutter or the lens alone needs more. Default: 1.3 |
| **Same zoom for the whole file** | For a shot that you cut into pieces. Normally every piece gets the crop it needs, and the size of the picture can change at a cut. With this switch the crop is chosen for the whole file, so all pieces that have it look the same. [More](#the-same-crop-for-all-pieces-of-a-shot). Default: off |
| **Focal length** | Not a setting. It shows the focal length that Stabilis reads from the file, for example 35 mm. Two numbers, such as 20–25 mm, mean that the lens was zoomed during the recording. "not read yet": it appears when Stabilis draws a frame of the clip. If the text stays, the source file is missing or the effect is not on a camera clip. "not recorded": there is no focal length in the file. If the red strip asks for it, enter it in the next field |
| **Lens focal length (mm)** | Only for a lens that does not report its focal length, such as a manual lens or a simple adapter. Enter the number on the lens. When the file has a focal length, this field has no effect, and on the Edit page it is hidden. Default: 0 |
| **Show clip info on the picture** | Draws a dark strip with the camera, the lens, the SteadyShot mode and the chosen zoom. Switch it off before you render, because the strip is rendered too |
| **Advanced > First / Last frame used** | The frames of the source file the zoom is chosen for. −1 in both: the part of the clip that is on the timeline, and all parts that the Stabilis window or script noted. No effect while **Same zoom for the whole file** is on |
| **Advanced > Frame offset** | Moves the motion data against the picture by some frames. Normally 0. Above 12 or below −12 the crop is chosen for the whole file |

**How to choose.** Start with the defaults. If the clip is still restless, raise Smoothing to 1 or 1.5. Switch on the clip info: if it says that smoothing is reduced in many frames, the shake needs more room, and only a higher Max zoom helps. If the crop is too tight for you, lower Max zoom; the strongest moments then stay a little shakier.

## Crop only for the parts you use

The crop has to be large enough for the strongest moment. That is often the bump when you press the record button, which is not even in your edit. So Stabilis looks only at the part of the clip that is on the timeline, with half a second to spare on each side. You do not have to switch anything on.

- **After a trim the crop is chosen anew.** If you use Resolve's render cache, choose **Playback > Delete Render Cache > All** afterwards. Resolve keeps the frames it has cached, with the old crop, and the size of the picture could jump between old and new frames.
- **Slow motion, fast motion and clips that play backwards** work too. If the speed changes during the clip, Stabilis cannot tell which part is used, and the crop is chosen for the whole file. The same can happen with an unusual speed such as 110% near the start or the end of the file. You can enter the frames yourself in **Advanced > First frame used** and **Last frame used**. The numbers count the frames of the source file from 0.
- **Show clip info on the picture** tells you what the zoom was chosen for.

This was measured in Resolve Studio on a Mac. In the free edition, on Windows and on Linux nobody has checked it yet. If Resolve does not name the used part there, the crop is chosen for the whole file.

### The same crop for all pieces of a shot

Stabilis sees one clip at a time. If you cut a shot into pieces, every piece gets the crop it needs. In calm shots, for example on a tripod, that is the same for all of them. In handheld shots it is often not: we cut 82 handheld recordings into pieces of five seconds, and the size of the picture changed by more than 1% at every second cut and by more than 5% at every third. Where you left something out, this looks like a small punch-in. Where the shot goes on after the cut, you will see a jump.

There are two ways to give all pieces the same crop:

**1. The switch.** Switch on **Same zoom for the whole file** in the Inspector for every piece. The crop is then chosen for the whole recording, so it can be larger than needed.

**2. The Stabilis window** (Resolve Studio on macOS and Windows). It looks at the whole timeline, so the crop is chosen for all pieces together and for nothing else. Choose **Workspace > Workflow Integrations > Stabilis** once after every start of Resolve. A small window shows what it is watching. You can close it; it keeps working until you quit Resolve.

- Every few seconds it notes which parts of each file are on the current timeline.
- Other timelines that used the same file in the last 90 days count too, so a shot looks the same in all of them. A timeline with nearly the whole file, such as a selects timeline, is left out while another one uses the file, unless it is the timeline that is open.
- After an edit, wait a few seconds before you render. The crop follows the new notes when no picture has been drawn for about two seconds.
- It does not look inside compound clips, multicam clips and nested timelines. For a clip inside a compound clip the crop also covers its own part, so it can differ from the crop outside.
- If you stop using the window, delete its notes, or the crop stays as large as they ask for: quit Resolve and delete the file `ranges.json` ([where it is](#where-the-files-are)).

**On Linux** Resolve cannot open the Stabilis window. Run **Workspace > Scripts > Stabilis - Update Ranges** on the Edit page after editing instead. It does the same once. It is also there on macOS and Windows, if you prefer to do it by hand.

The notes in `ranges.json` are paths of the files, names of the timelines and projects, and frame numbers. The file stays on your computer.

## Vertical timelines and punch-ins: the Fusion way

On the Fusion page an effect gets the whole recorded picture, before the Inspector and the timeline change it. So a clip that is stabilized there can be zoomed and moved in the Inspector, and it can be used on a timeline of another shape. In Resolve Studio a script sets this up:

1. If Stabilis is already on the clip as an effect, remove it.
2. On the Edit page select one or more clips.
3. Choose **Workspace > Scripts > Stabilis - Stabilize Selected**.

The script adds a small Fusion composition to each clip: MediaIn, Stabilis, MediaOut. The crop is chosen for the part between the clip's in and out points. If you trim or slip the clip later, run the script again: we have not tested whether the crop follows by itself. The settings are on the Fusion page. A window shows the result for every clip.

If you cut a shot into pieces, every piece gets its own crop here too, and the Stabilis window does not change that. For one crop, switch on **Same zoom for the whole file** in the settings of Stabilis on the Fusion page, for every piece.

The results in the window mean:

- `stabilized`: done.
- `updated`: the clip already had Stabilis, and only its links were renewed. Running the script again does no harm.
- `skipped`: the clip already has its own Fusion composition. Add Stabilis there yourself, right after MediaIn, and run the script again.

## Filming for Stabilis

- **Switch off optical stabilization in the lens** (OSS). Some lenses do not record what they did, and then the data does not match the picture. SteadyShot in the camera can stay on.
- **Use a short shutter time.** Motion blur stays in the picture and looks odd when the frame no longer moves.
- **Do not use S&Q, or 4K at 100p or 120p,** if you want to stabilize the clip. On the A7S III these files have no gyro data, and other cameras may do the same. Clips in 4K at 25p and 50p had it.
- **Leave room around your subject.** Handheld clips usually need some crop.
- **Dynamic Active** already removes a lot of shake in the camera, but not all of what it did is in the data. Stabilis therefore leaves the fastest shake in this mode as it is. With *Active* it can correct more.

## Slow playback on Windows and Linux

On a Mac Stabilis runs on the GPU. The test versions for Windows and Linux run on the processor (CPU). 4K will probably play slower than real time there. Your rendered files are not affected. Two things help while you edit:

- **The render cache.** Choose **Playback > Render Cache > Smart**. On the Edit page, also right-click the clip and choose Stabilis under **Render Cache OFX Filter**, because Resolve caches effects by itself only on the Color page. After a trim choose **Playback > Delete Render Cache > All**: Resolve keeps the old frames, and the size of the picture could jump between old and new ones.
- **A smaller timeline.** Set the timeline to 1920×1080. Set it back to the full size before you render: on the Edit and Color pages Stabilis gets the picture in the size of the timeline, so a small timeline gives a less sharp 4K file.

## When something does not work

### The red strip

When a clip cannot be stabilized, the picture stays as it was and a red strip at the top says why. **The strip is also in your renders**, so that you do not deliver a shaky clip without knowing. Remove the cause, or remove the effect from the clip.

| The strip says | What to do |
|---|---|
| … recorded no gyro data for this clip | The camera did not save any. Use Resolve's own stabilizer: Inspector > Stabilization |
| This file has no motion data from a Sony camera | You are using a copy, a proxy or an export, or a clip from another camera. Use the original file |
| The lens did not report its focal length | Enter it under **Lens focal length (mm)** |
| The timeline has a different shape than this clip | Use a timeline with the clip's aspect ratio, or [the Fusion way](#vertical-timelines-and-punch-ins-the-fusion-way) |
| Put Stabilis on the camera clip itself | Remove it from the Adjustment Clip or timeline and put it on the clip. For a freeze frame, see [rule 3](#rules-for-a-correct-picture) |
| This clip is rotated | Vertical clips that carry a rotation mark do not work yet |
| The source file cannot be found | Connect the drive. Stabilis tries again by itself after a few seconds |
| There is not enough free memory | Windows and Linux only. Reading a long clip takes several gigabytes for a moment. Close other programs; Stabilis then tries again by itself. If that is not enough, restart Resolve |
| The motion data of this clip is incomplete | Please [report your camera and recording mode](https://github.com/Hocide/stabilis/issues/new?template=camera-report.yml) |

### Other problems

- **Nothing changes and there is no red strip.** Switch on **Show clip info on the picture**. If the strip says that Resolve does not say which file this is, the effect is on a compound clip or something else that is not a camera clip: put it on the clip itself. On Linux nobody knows yet whether Resolve says it at all. If you see this text there on a camera clip, please [send a test report](https://github.com/Hocide/stabilis/issues/new?template=test-report.yml).
- **Stabilis is not in the Effects list.** Restart Resolve. If it is still missing, look in **DaVinci Resolve > Preferences > System > Video Plugins**. If Stabilis is switched off or marked as failed there, switch it on, save and restart Resolve. On Windows and Linux there is [one more step](#resolve-remembers-a-plugin-that-failed). The Mac App Store edition of Resolve may not load all plugins; use the one from the Blackmagic Design website.
- **Stabilis is not under Workflow Integrations or Scripts.** These menus need Resolve Studio. The scripts are listed only while the Edit page is open. On Linux there are only the scripts.
- **The picture moves in a strange way, or wobbles at the edges.** Check [the rules](#rules-for-a-correct-picture), above all the Inspector. Check that the lens did not stabilize by itself. If your camera is not in the [list of tested cameras](../README.md#cameras), please send a [camera report](https://github.com/Hocide/stabilis/issues/new?template=camera-report.yml).
- **The picture changes its size at a cut.** Switch on **Same zoom for the whole file** for every piece of the shot. If the effect is on the clip itself and not on the Fusion page, [the Stabilis window](#the-same-crop-for-all-pieces-of-a-shot) helps too.
- **The crop is larger than you expected.** Switch on **Show clip info on the picture**. It says what the zoom was chosen for. If you use the Stabilis window or the script, another timeline may use a shakier part of the same file. To forget all timelines, quit Resolve and delete `ranges.json` ([where it is](#where-the-files-are)).
- **The crop did not change after an edit, or it jumps in the middle of a clip.** Resolve is showing old frames from its render cache. Use **Playback > Delete Render Cache > All**. If you use the Stabilis window under Workflow Integrations, also check that it shows the name of your timeline, and stop playback for a moment.

### Resolve remembers a plugin that failed

If Resolve could not load Stabilis once, it does not try again, even after you install a newer version. Preferences > System > Video Plugins is the first place to look. If that does not help on Windows or Linux:

1. Quit Resolve.
2. Rename the file in which Resolve keeps its list of plugins, for example to `OFXPluginCacheV2.old`:
   - Windows: `%APPDATA%\Blackmagic Design\DaVinci Resolve\Support\OFXPluginCacheV2.xml`
   - Linux: `~/.local/share/DaVinciResolve/configs/OFXPluginCacheV2.xml`
3. Start Resolve. It writes a new list and tries all plugins again, also those that failed before. This start can take longer.

### Where the files are

| | Timeline notes | Log |
|---|---|---|
| macOS | `~/Library/Application Support/Stabilis/ranges.json` | `~/Library/Logs/Stabilis/stabilis.log` |
| Windows | `%LOCALAPPDATA%\Stabilis\ranges.json` | `%LOCALAPPDATA%\Stabilis\Logs\stabilis.log` |
| Linux | `~/.local/share/Stabilis/ranges.json` | `~/.local/share/Stabilis/Logs/stabilis.log` |

To open such a folder, enter its path without the name of the file: on a Mac in the Finder under **Go > Go to Folder**, on Windows in the address bar of the File Explorer. The Linux folder is hidden in most file managers, because its name starts with a dot; many show it with Ctrl+H.

### Report a problem

[Open an issue](https://github.com/Hocide/stabilis/issues/new/choose) and attach the log, `stabilis.log` ([where it is](#where-the-files-are)). It holds the names of your video files and can hold the names of folders. Look through it before you post it. If there is no log, Resolve has not loaded Stabilis: say so in the report.

## Update

Download the new version and [install it](#install) the same way. It replaces the old one. Your projects keep the effect and its settings. Clips can look a little different after an update, because the method gets better. If a project has to stay exactly the same, finish it before you update.

**From 0.2 to 0.3:** the crop is now chosen for the part of each clip that is on the timeline. In 0.2 this happened only with the Stabilis window or script; without them it was chosen for the whole file. If you did not use them, many clips show more of the picture now, and in a handheld shot that is cut into pieces the size of the picture can change at the cuts. To get the old crop back, switch on **Same zoom for the whole file**. If you use the render cache, delete it once after the update (**Playback > Delete Render Cache > All**).

## Uninstall

Quit Resolve first. After the removal, clips in your projects that had the effect are shown without it.

**macOS.** Open Terminal and run these commands. They ask for the password of your Mac.

```bash
sudo rm -rf "/Library/OFX/Plugins/Stabilis.ofx.bundle"
sudo rm -rf "/Library/Application Support/Blackmagic Design/DaVinci Resolve/Workflow Integration Plugins/io.github.hocide.stabilis"
sudo rm -f "/Library/Application Support/Blackmagic Design/DaVinci Resolve/Fusion/Scripts/Edit/Stabilis - Stabilize Selected.py"
sudo rm -f "/Library/Application Support/Blackmagic Design/DaVinci Resolve/Fusion/Scripts/Edit/Stabilis - Update Ranges.py"
sudo pkgutil --forget io.github.hocide.stabilis.pkg
```

These two remove the notes and the log of your user account:

```bash
rm -rf ~/Library/"Application Support"/Stabilis
rm -rf ~/Library/Logs/Stabilis
```

**Windows.** Open **Settings > Apps**, find Stabilis in the list of apps and choose **Uninstall**. The notes and the log of your user account stay in the folder `%LOCALAPPDATA%\Stabilis`; you can delete it.

**Linux.** Run `./uninstall.sh` in the unpacked folder. If you no longer have the folder, download and unpack Stabilis again. The notes and the log of your user account stay in the folder `~/.local/share/Stabilis`; you can delete it.
