# Testing Stabilis on Windows and Linux

Thank you for trying it. The versions for Windows and Linux are test versions. You need no special knowledge to help, and "it works" is as useful as "it does not".

**What has been checked.** GitHub's machines (Windows Server, Rocky Linux 8, Ubuntu) build Stabilis, install it, run the installed effect without Resolve and remove it again. A made-up clip with gyro data is stabilized, and the picture agrees with the engine to 0.03 pixels.

**What nobody knows yet:**

- whether Resolve loads the effect,
- on Linux, whether Resolve tells the effect which file and which frame it shows. Without this Stabilis cannot work,
- whether Resolve tells the effect which part of a clip is on the timeline. If not, the crop is larger than needed,
- how fast it plays. The effect works on the processor. On GitHub's machines with 4 cores, one UHD frame took between 55 and 130 ms for the correction alone, on Linux and on Windows alike. Resolve's own work comes on top,
- whether files are found on network drives, and in folders whose names have letters such as é, ł or 日.

## What to try

Use a copy of a project, or a new one, and an original clip from a Sony camera. The timeline needs the shape of the clip, for example 16:9.

1. [Install Stabilis](guide.md#install) and start Resolve.
2. On the Edit page open **Effects > Open FX > Filters** and drag **Stabilis** onto the clip. Not in the list? See [below](#if-stabilis-is-not-in-the-list).
3. Switch on **Show clip info on the picture** in the Inspector. The dark strip should name your camera and the lens. If there is a red strip, note its text.
   Cut the clip to a few seconds. The strip should then say that the zoom was chosen for the used part of the clip, or for the whole file because the used part needs about the same. Both are right. If it says that the used part is not known, please tell us.
4. Play the clip with the effect on and off. Is it steadier? Does something look wrong? Does Resolve reach the frame rate of the timeline?
5. Switch the clip info off, render a few seconds and look at the file.

If you have more time:

- Use the effect in a node on the Color page.
- Resolve Studio on Windows: open **Workspace > Workflow Integrations > Stabilis**. On Linux run **Workspace > Scripts > Stabilis - Update Ranges** on the Edit page. The clip info should then say that the zoom was chosen for the parts used on your timelines, the same for all pieces of a file.
- Try a clip on a network drive, or in a folder with letters such as é, ł or 日 in its name.

## Send the result

Fill in the [test report](https://github.com/Hocide/stabilis/issues/new?template=test-report.yml) and attach the log:

- Windows: `%LOCALAPPDATA%\Stabilis\Logs\stabilis.log`
- Linux: `~/.local/share/Stabilis/Logs/stabilis.log`

It holds the names of your video files and can hold the names of folders. The report is public, so look through the log first.

## If Stabilis is not in the list

1. Look for the log of Stabilis. If there is none, Resolve has not loaded the effect. Please say so in the report.
2. Follow the two steps in the guide: [Video Plugins](guide.md#other-problems), then [the list of plugins](guide.md#resolve-remembers-a-plugin-that-failed).
3. Still missing? Resolve's own log may say why. These commands show only the lines about Stabilis. Copy them into the report.

   Windows, in PowerShell:

   ```powershell
   Select-String Stabilis "$env:APPDATA\Blackmagic Design\DaVinci Resolve\Support\logs\davinci_resolve.log"
   ```

   Linux:

   ```bash
   grep -rh Stabilis ~/.local/share/DaVinciResolve/logs
   ```

4. On Linux, Resolve first tries every plugin in a small program of its own. You can do the same. The last line should be 0:

   ```bash
   /opt/resolve/bin/OFXLoader /usr/OFX/Plugins/Stabilis.ofx.bundle/Contents/Linux-x86-64/Stabilis.ofx; echo $?
   ```
