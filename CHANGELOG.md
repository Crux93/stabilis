# Changelog

## 0.3.0

**The crop fits the part you use, without any setup**

- Stabilis now sees which part of a clip is on the timeline and chooses the crop for it. Until now this needed the Stabilis window or a script; without them the crop was chosen for the whole file. For handheld shots the crop is about 7% smaller on average (calculated for pieces of five seconds from 82 recordings).
- **This changes projects made with 0.2** in which you did not use the Stabilis window or script: many clips show more of the picture, and if a handheld shot is cut into pieces, the size of the picture can change at the cuts. Finish such a project before you update, or use the new switch.
- New switch: **Same zoom for the whole file**. All pieces of a shot that have it get the same crop, as in 0.2. In Resolve Studio the Stabilis window does the same and can need less crop.
- After trimming, delete the render cache if you use it. Resolve keeps the old frames.
- If the speed changes during a clip, the crop is still chosen for the whole file.
- This was tested in Resolve Studio on a Mac, not in the free edition.

**Test versions for Windows and Linux**

- Stabilis now also comes for Windows 10 and 11 and for Linux. These versions were built and tested without Resolve, and nobody has tried them in Resolve yet. Use a copy of your project, and [tell us how it goes](https://github.com/Hocide/stabilis/issues/new?template=test-report.yml), good or bad.
- They work on the processor, not on the graphics card. 4K will probably play slower than real time. [The guide](https://github.com/Hocide/stabilis/blob/main/docs/guide.md#slow-playback-on-windows-and-linux) says what helps.
- Linux needs Resolve Studio. The Stabilis window does not exist there; the script "Stabilis - Update Ranges" does the same.
- The installer for Windows is not signed, so Windows asks you to allow it. Smart App Control in Windows 11 can block it.

**Smaller changes**

- On a freeze frame, the red strip now says why it does not work.
- If you use the Stabilis window or a script, the new crop after a cut or trim in a very long recording is ready faster.

## 0.2.1

- A new row in the Inspector, "Focal length", shows the focal length that Stabilis reads from the file. If the lens was zoomed during the recording, it shows a range.
- On the Edit page, the field "Lens focal length (mm)" is hidden when the file has the focal length. It never had an effect then.
- Stabilis has an icon: a shaky line that becomes a smooth wave.
- A very small zoom no longer appears as "35–35 mm" in the clip info on the picture.

## 0.2.0

The first public version.

**The effect**

- Stabilizes clips from the gyro, sensor, lens and readout data that Sony cameras save in the file. Works on the Edit, Color and Fusion pages of DaVinci Resolve, on the GPU.
- One crop for the whole clip. Where the crop you allow is not enough, smoothing is reduced only for that moment and eased in and out.
- A zoom of the lens during the shot stays in the picture.
- The way the gyro is built into the camera is read from the file, because it differs between cameras.
- If a lens records its own optical stabilization, that data is used. This is not tested yet.
- "Show clip info on the picture" shows the camera, the lens, the SteadyShot mode and the chosen zoom.
- A red strip on the picture says why a clip cannot be stabilized.

**For Resolve Studio**

- The Stabilis window under Workspace > Workflow Integrations tells the effect which parts of each file are on the timeline, so the crop fits those parts.
- The script "Stabilis - Stabilize Selected" stabilizes clips through Fusion, for vertical timelines and punch-ins. "Stabilis - Update Ranges" does the job of the window once.

**Known limits**

- Tested with the ZV-E1, the A7S III and the A7C II, in Resolve Studio on Apple silicon. Everything else is untested.
- The installer is not signed, so macOS asks you to allow it. The guide shows how.
- On a compound clip Resolve does not say which file is shown. The effect then does nothing, and there is no red strip.
- No gyro data in S&Q clips and in 4K 100p clips from the A7S III: these cannot be stabilized. Clips marked as rotated are not supported.
