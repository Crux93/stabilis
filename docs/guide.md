# Stabilis guide

Contents: [install](#install) · [first clip](#first-clip) · [rules](#rules-for-a-correct-picture) · [settings](#settings) · [crop only for the used parts](#crop-only-for-the-parts-you-use) · [Fusion way](#vertical-timelines-and-punch-ins-the-fusion-way) · [filming](#filming-for-stabilis) · [when something does not work](#when-something-does-not-work) · [update](#update) · [uninstall](#uninstall)

## Install

You need a Mac with Apple silicon, macOS 15 or newer, and DaVinci Resolve 21.1 or newer from the [Blackmagic Design website](https://www.blackmagicdesign.com/products/davinciresolve). A later version of Resolve may ask for a newer macOS.

1. [Download Stabilis.pkg](https://github.com/Hocide/stabilis/releases/latest/download/Stabilis.pkg). Older versions are on the [releases page](https://github.com/Hocide/stabilis/releases).
2. Save your work and quit Resolve.
3. Open the downloaded file and follow the installer. It asks for the password of your Mac, because Resolve's plugins are in a folder for all users.
4. Start Resolve. It looks for new plugins only when it starts.

### If macOS blocks the installer

The installer has no paid Apple signature, so macOS stops it the first time.

1. In the warning click **Done**, not Move to Trash.
2. Open **System Settings > Privacy & Security** and scroll down to **Security**.
3. Next to the message about Stabilis click **Open Anyway** and confirm with your password.

The button is there for about an hour after the warning. If you do not see it, open the installer once more. On a Mac that a company manages, the button may be missing.

### Check the download

The release page shows a SHA-256 checksum. Open Terminal, type `shasum -a 256` and a space, drag the downloaded file into the window and press Return. The long number has to be the same as on the release page.

## First clip

1. **Resolve Studio only:** choose **Workspace > Workflow Integrations > Stabilis**. Do this once after every start of Resolve. A small window shows what Stabilis is watching. You can close it; it keeps working until you quit Resolve. [What it is for](#crop-only-for-the-parts-you-use).
2. On the **Edit** page open **Effects > Open FX > Filters** and find **Stabilis**. Drag it onto a clip.
3. Play the clip. The settings are in the Inspector, under **Effects**.

On the **Color** page drag Stabilis from the Effects panel onto a node, or onto an empty place in the node graph and connect it. Before or after your colour nodes makes no difference to the movement.

The first frame can take a few seconds when the file is long, because Stabilis reads the motion data of the whole file. After that it is fast.

To use it on many clips, copy one clip and choose **Paste Attributes** with the effect on the others. Every clip is read from its own file.

## Rules for a correct picture

**1. Do not zoom, move or rotate the same clip in the Inspector.** On the Edit and Color pages Resolve does this before Stabilis sees the picture, and it does not tell Stabilis. The correction would then be too large or in the wrong place. Put an **Adjustment Clip** above the clip and zoom there, or use [the Fusion way](#vertical-timelines-and-punch-ins-the-fusion-way).

**2. The timeline must have the shape of the clip,** for example 16:9 for 16:9 clips. The resolution does not matter: a UHD clip on an HD timeline is fine. This needs Resolve's normal scaling, **Scale entire image to fit** (Project Settings > Image Scaling). With **Center crop with no resizing** the correction is wrong. On a timeline of another shape you see a red strip.

**3. Put Stabilis on the camera clip itself.** On an Adjustment Clip, a compound clip or the whole timeline, Resolve does not say which frame of which file is shown, so Stabilis leaves the picture as it is. Do not count on a red strip there: on a compound clip there is none.

**4. Use the original files from the camera.** Proxies from the camera, converted copies and exports have no gyro data. Stabilis reads the source file of the clip, so its drive must be connected, also when you render. Resolve's own proxies and optimized media have not been tested.

**5. Switch off Resolve's own stabilizer** (Inspector > Stabilization) on the same clip, for the same reason as rule 1.

## Settings

| Setting | What it does |
|---|---|
| **Smoothing (s)** | How long the movement of the camera is averaged over. Higher is steadier. Fast shake goes first; slow pans stay. 0 leaves the camera's own movement and corrects only rolling shutter and the lens. Default: 0.5 |
| **Max zoom** | The largest magnification allowed to hide the moving edges. 1.3 means 30%. Stabilis uses only as much as the clip needs. If even this is not enough, smoothing is reduced for that moment. It is exceeded only when correcting rolling shutter or the lens alone needs more. Default: 1.3 |
| **Focal length** | Not a setting. It shows the focal length that Stabilis reads from the file, for example 35 mm. Two numbers, such as 20–25 mm, mean that the lens was zoomed during the recording. "not read yet": it appears when Stabilis draws a frame of the clip. If the text stays, the source file is missing or the effect is not on a camera clip. "not recorded": there is no focal length in the file. If the red strip asks for it, enter it in the next field |
| **Lens focal length (mm)** | Only for a lens that does not report its focal length, such as a manual lens or a simple adapter. Enter the number on the lens. When the file has a focal length, this field has no effect, and on the Edit page it is hidden. Default: 0 |
| **Show clip info on the picture** | Draws a dark strip with the camera, the lens, the SteadyShot mode and the chosen zoom. Switch it off before you render, because the strip is rendered too |
| **Advanced > First / Last frame used** | The frames of the source file the zoom is chosen for. −1 in both: the parts on the timeline if they are known, otherwise the whole file. 0 and −1: the whole file, always |
| **Advanced > Frame offset** | Moves the motion data against the picture by some frames. Normally 0 |

**How to choose.** Start with the defaults. If the clip is still restless, raise Smoothing to 1 or 1.5. Switch on the clip info: if it says that smoothing is reduced in many frames, the shake needs more room, and only a higher Max zoom helps. If the crop is too tight for you, lower Max zoom; the strongest moments then stay a little shakier.

## Crop only for the parts you use

The crop has to be large enough for the strongest moment. That is often the bump when you press the record button, which is not even in your edit. Resolve does not tell an effect which part of a file is on the timeline. So Stabilis has a helper for **Resolve Studio**:

- Choose **Workspace > Workflow Integrations > Stabilis** once after every start of Resolve.
- Every few seconds it notes which parts of each file are on the current timeline. The effect then chooses one crop for the parts that are used, with half a second to spare on each side.
- All pieces of one file get the same crop, so jump cuts within a shot match.
- Other timelines that used the same file in the last 90 days count too, so a shot looks the same in all of them. A timeline with nearly the whole file, such as a selects timeline, is left out while another one uses the file.
- After you change the edit, the crop is chosen anew. This waits until the picture has not been drawn for about two seconds, so it does not change in the middle of a normal render. If single frames take longer than two seconds to render, wait a few seconds after your last edit before you start.
- Clips inside compound clips, multicam clips and nested timelines are not seen. For them the crop is chosen for the whole file.

If you prefer to do it by hand, open the **Edit** page and run **Workspace > Scripts > Stabilis - Update Ranges** after editing. It does the same once.

**In the free edition** neither is available, because Resolve allows them only in Studio. The crop is then chosen for the whole file. You can enter the frames yourself in **Advanced > First frame used** and **Last frame used**. The numbers count the frames of the source file from 0.

The helper keeps its notes in `~/Library/Application Support/Stabilis/ranges.json`: paths of the files, names of the timelines and projects, and frame numbers. The file stays on your Mac.

## Vertical timelines and punch-ins: the Fusion way

On the Fusion page an effect gets the whole recorded picture, before the Inspector and the timeline change it. So a clip that is stabilized there can be zoomed and moved in the Inspector, and it can be used on a timeline of another shape. In Resolve Studio a script sets this up:

1. If Stabilis is already on the clip as an effect, remove it.
2. On the Edit page select one or more clips.
3. Choose **Workspace > Scripts > Stabilis - Stabilize Selected**.

The script adds a small Fusion composition to each clip: MediaIn, Stabilis, MediaOut. The crop is chosen for the part between the clip's in and out points. If you trim or slip the clip later, run the script again: we have not tested whether the crop follows by itself. The settings are on the Fusion page. A window shows the result for every clip:

- `stabilized`: done.
- `updated`: the clip already had Stabilis, and only its links were renewed. Running the script again does no harm.
- `skipped`: the clip already has its own Fusion composition. Add Stabilis there yourself, right after MediaIn, and run the script again.

## Filming for Stabilis

- **Switch off optical stabilization in the lens** (OSS). Some lenses do not record what they did, and then the data does not match the picture. SteadyShot in the camera can stay on.
- **Use a short shutter time.** Motion blur stays in the picture and looks odd when the frame no longer moves.
- **Do not use S&Q, or 4K at 100p or 120p,** if you want to stabilize the clip. On the A7S III these files have no gyro data, and other cameras may do the same. Clips in 4K at 25p and 50p had it.
- **Leave room around your subject.** Handheld clips usually need some crop.
- **Dynamic Active** already removes a lot of shake in the camera, but not all of what it did is in the data. Stabilis therefore leaves the fastest shake in this mode as it is. With *Active* it can correct more.

## When something does not work

### The red strip

When a clip cannot be stabilized, the picture stays as it was and a red strip at the top says why. **The strip is also in your renders**, so that you do not deliver a shaky clip without knowing. Remove the cause, or remove the effect from the clip.

| The strip says | What to do |
|---|---|
| … recorded no gyro data for this clip | The camera did not save any. Use Resolve's own stabilizer: Inspector > Stabilization |
| This file has no motion data from a Sony camera | You are using a copy, a proxy or an export, or a clip from another camera. Use the original file |
| The lens did not report its focal length | Enter it under **Lens focal length (mm)** |
| The timeline has a different shape than this clip | Use a timeline with the clip's aspect ratio, or [the Fusion way](#vertical-timelines-and-punch-ins-the-fusion-way) |
| Put Stabilis on the camera clip itself | Remove it from the Adjustment Clip, compound clip or timeline and put it on the clip |
| This clip is rotated | Vertical clips that carry a rotation mark do not work yet |
| The source file cannot be found | Connect the drive. Stabilis tries again by itself after a few seconds |
| The motion data of this clip is incomplete | Please [report your camera and recording mode](https://github.com/Hocide/stabilis/issues/new?template=camera-report.yml) |

### Other problems

- **Nothing changes and there is no red strip.** Switch on **Show clip info on the picture**. If the strip says that Resolve does not say which file this is, the effect is on a compound clip or something else that is not a camera clip: put it on the clip itself.
- **Stabilis is not in the Effects list.** Restart Resolve. If it is still missing, look in **DaVinci Resolve > Preferences > System > Video Plugins** and see whether Stabilis is switched off or marked as failed. The Mac App Store edition of Resolve may not load all plugins; use the one from the Blackmagic Design website.
- **Stabilis is not under Workflow Integrations or Scripts.** These menus need Resolve Studio. The scripts are listed only while the Edit page is open.
- **The picture moves in a strange way, or wobbles at the edges.** Check [the rules](#rules-for-a-correct-picture), above all the Inspector. Check that the lens did not stabilize by itself. If your camera is not in the [list of tested cameras](../README.md#cameras), please send a [camera report](https://github.com/Hocide/stabilis/issues/new?template=camera-report.yml).
- **The crop is larger than you expected.** Switch on **Show clip info on the picture**. It says what the zoom was chosen for. Another timeline may use a shakier part of the same file. To forget all timelines, quit Resolve and delete `~/Library/Application Support/Stabilis/ranges.json`.
- **The crop did not change after an edit.** Stop playback for a moment. Check that the Stabilis window under Workflow Integrations shows the name of your timeline. If old frames stay, use **Playback > Delete Render Cache > All**.

### Report a problem

[Open an issue](https://github.com/Hocide/stabilis/issues/new/choose) and attach the log. In Finder choose **Go > Go to Folder**, enter `~/Library/Logs/Stabilis` and take `stabilis.log`. It holds the names of your video files, but not their folders. Look through it before you post it.

## Update

Download the new installer and run it. It replaces the old version. Your projects keep the effect and its settings. Clips can look a little different after an update, because the method gets better. If a project has to stay exactly the same, finish it before you update.

## Uninstall

Quit Resolve, open Terminal and run these commands. They ask for the password of your Mac.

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

Clips in your projects that had the effect are then shown without it.
