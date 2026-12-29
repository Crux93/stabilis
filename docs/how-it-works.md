# How Stabilis works

This page is for the technically curious. You do not need it to use the plugin; [guide.md](guide.md) explains that.

Many Sony cameras write a second track next to the picture: how the camera turned, where the sensor was, which part of it was read, and what the lens looked like, for every frame. Stabilis reads that track, works out where the camera was pointing, plans a smoother movement, and resamples every frame as if the camera had moved that way. It does not analyse the picture.

Contents: [what the camera records](#what-the-camera-records), [the camera model](#the-camera-model), [the smoothed path](#the-smoothed-path), [the crop](#the-crop), [SteadyShot modes](#steadyshot-modes), [the used part of the clip](#the-used-part-of-the-clip), [resampling](#resampling), [measured accuracy](#measured-accuracy), [limits](#limits), [credits](#credits).

## What the camera records

The metadata track (`rtmd`) has one packet per video frame. `stabilis probe CLIP` shows what a clip contains. Stabilis uses these parts:

| Data | What it is | Example |
|---|---|---|
| Gyroscope | how fast the camera turns around three axes, and how the gyro is mounted in the body | 2000 samples per second: 80 per frame at 25p |
| Sensor shift (IBIS) | position of the movable sensor in nanometres, and its rotation | 8 samples per frame at 25p |
| Capture window | the part of the sensor that became the picture | ZV-E1 in Dynamic Active: a 1.43× crop that moves from frame to frame |
| Readout timing | exposure time, and how long the sensor takes to read all rows | from the first row to the last: about 9 ms on the ZV-E1 and A7S III, 27 ms on the A7C II |
| Lens | focal length, and a curve that says at which angle light arrives at each distance from the centre | the curve can change with every frame |
| Correction mesh | 9×9 points that describe how the camera warped the picture before saving it | distortion correction, which changes a little as the sensor moves; in Dynamic Active also rotation and small shifts |
| Band table | eight horizontal bands of an extra shear against rolling shutter | only in Dynamic Active |
| Lens shift (OSS) | position of the stabilizing lens group, if the lens reports it | none of our clips had it |

The examples are from the ZV-E1, A7S III and A7C II clips we examined, all in 25p. Other cameras and modes can differ. The accelerometer is recorded too, but Stabilis does not use it.

Some clips have no motion data at all, for example the S&Q clips and the A7S III clip in 4K 100p that we examined. Some cameras never record it; Gyroflow keeps a [list of cameras](https://docs.gyroflow.xyz/app/getting-started/supported-cameras/sony). Such clips cannot be stabilized this way.

## The camera model

The model answers one question: from which direction in the world did the light of this recorded pixel come? For a pixel of a frame it goes back through everything that happened to the light:

1. **Capture window.** Find the pixel's place on the sensor.
2. **Bands and mesh.** Undo the warp the camera applied before saving, to get the point where the light really hit the sensor.
3. **Readout time.** The sensor is read row by row, so every row has its own time. All following steps use the time of this row. This is what corrects rolling shutter.
4. **Sensor shift.** Add the sensor's rotation and offset at that time, to get the position relative to the lens axis. If the lens reports its own shift, that is subtracted.
5. **Lens.** Turn the distance from the axis into an angle.
6. **Orientation.** Turn the ray with the camera orientation at that time, which is the sum of all gyro samples up to it.

The renderer needs the opposite direction: where in the recorded frame is this direction in the world? That goes through the same steps in reverse. The row, and therefore the time, is known only at the end, so the calculation is repeated three times.

```text
ray_cam = R(t)⁻¹ · ray_world                    camera orientation at the time t of the row
u       = lens(ray_cam)                         position relative to the lens axis, in sensor pixels
s       = C + Rot(−ρ(t)) · (u − d(t))           C: centre of the sensor; d: sensor shift − lens shift; ρ: sensor rotation
p       = mesh⁻¹(s) − bands                     the camera's own warp
q       = (p − window origin) · video size / window size
```

Some details:

- **Lens curve.** It is used only when the camera did not correct distortion itself. With in-camera correction the saved picture is already free of distortion, and applying the curve again made the prediction slightly worse.
- **Lenses that report nothing.** A manual lens records no focal length. You can type it in, and the lens is then treated as free of distortion.
- **Zooming during the shot.** The focal length is taken per frame, so a zoom stays in the picture. While it changes it is averaged over a few frames, because cameras record it in coarse steps.
- **Gyro axes.** The file says how the gyro is mounted. For two bodies there is also a small correction, found by comparing the model with the picture: on the ZV-E1 the roll axis is scaled by 0.954 and the gyro is turned by about 1.8° against the sensor; on the A7S III the yaw axis is scaled by 0.95.

The code is in `crates/sony/src/model.rs`. A reference version in Python is in `eval/sony_model.py`.

## The smoothed path

For every frame the model gives the *recorded view*: where the centre of the saved picture points, and how the picture is rolled. It includes everything the camera already did, such as sensor shift and the moving capture window.

The *path* is a smoothed version of these recorded views. Each frame gets the average of the views around it, weighted with a bell curve (a Gaussian). "Smoothing (s)" is the width of the bell, its standard deviation: at 0.5 s, movement slower than about a quarter of a hertz mostly stays, and faster movement is taken out more and more. All frames are known in advance, so the average looks both back and ahead and the path does not lag behind the camera.

The path starts from the picture as it was saved, not from the raw gyro. With no smoothing the output therefore keeps the recorded framing (only rolling shutter and lens distortion are corrected), and the crop grows only with the correction that smoothing asks for.

## The crop

A stabilized frame is turned and shifted against the recorded one, so its edges would show. A crop (a zoom) hides them.

- **One crop for the whole clip.** Stabilis looks for the smallest zoom at which every used frame fits, with 4 pixels to spare for the resampling filter. The zoom stays the same from the first frame to the last, so the picture never breathes.
- **Max zoom is the limit.** If the smoothed path needs more, smoothing is reduced only around the moments that do not fit. It is reduced step by step until they fit, and eased in and out to avoid a jerk. The rest of the clip keeps the smoothing you asked for.
- **One exception.** The crop goes above the limit if even the recorded framing of a used frame does not fit. This can happen in a very fast movement, when correcting rolling shutter or the lens alone moves the edges.

How much crop a clip needs depends on how the camera moved. We calculated it for 300 whole recordings with the default settings (December 2026; calculated, not rendered):

| Mode | Clips | Median crop | At the limit of 1.3 |
|---|---|---|---|
| Active (A7S III, A7C II) | 240 | 1.04 | 32 clips |
| Dynamic Active (ZV-E1) | 56 | 1.30 | 45 clips |
| Standard (ZV-E1) | 4, on a tripod | 1.02 | none |

At the limit, smoothing is reduced on part of the recording. For the Dynamic Active clips the median was 15% of the frames.

A whole recording can include the moments when the camera is picked up and put down. The part you use on the timeline may need less: 1.05 instead of 1.15 for 300 frames of one Dynamic Active clip. See [the used part of the clip](#the-used-part-of-the-clip).

The code is in `crates/core/src/path.rs`.

## SteadyShot modes

The camera does not record which SteadyShot mode was set. Stabilis infers it from the data:

| Mode | How it is recognized | What the camera did to the picture |
|---|---|---|
| Off | the sensor stands still, no crop | nothing, except lens corrections |
| Standard | the sensor moves, no crop | moved the sensor |
| Active | a fixed crop of about 1.1× | moved the sensor; the distortion correction changes with it |
| Dynamic Active | the capture window moves | moved the sensor and the window, and warped the picture with the mesh and the bands |

In Off, Standard and Active, Stabilis stabilizes movement of every speed.

**In Dynamic Active, fast pitch and yaw stay as recorded.** The data predicts fast movement that is not in the picture. We compared the two in four parts of two ZV-E1 clips. At 8–10 Hz the picture showed only 16–72% of the predicted pitch and yaw, depending on the part. In Active mode on the A7S III it was 82–101%. The camera seems to remove this movement in a way it does not write down. Correcting movement that is not there would add jitter instead of removing it.

So in this mode the correction of pitch and yaw fades out as the movement gets faster. The limit is set at 4 Hz, but it is not a hard edge: at 25p Stabilis applies 87% of the correction at 2.5 Hz, 71% at 4 Hz, 35% at 7 Hz and 9% at 11 Hz. The rest of the movement stays as the camera recorded it. Roll is always stabilized fully, because there the data matches the picture much better.

## The used part of the clip

An editor often uses a few seconds of a long recording. The crop should fit those seconds, not the moment when the record button was pressed. Resolve tells an effect in every render call which part of the clip is on the timeline, in the time of the timeline. The engine turns it into file frames, also at another speed or backwards ([resolve-semantics.md](resolve-semantics.md#from-ofx-time-to-file-frames)), widens it by half a second for transitions and small trims, and chooses the crop for it. When the speed changes during the clip, the frames cannot be worked out, and the crop is chosen for the whole recording.

An effect only knows its own clip. If a shot is cut into pieces, each gets a crop of its own. We calculated what that means for 82 handheld recordings, cut into pieces of five seconds (December 2026): the crop of a piece is 7% smaller on average than the one for the whole recording. At 54% of the cuts the zoom changes by more than 1%, at 30% by more than 5%. In calm recordings nothing is gained. So if the whole recording needs at most 1% more zoom than the piece, and nothing in it reduces the smoothing, its crop is taken, and the cuts stay invisible.

"Same zoom for the whole file" always takes the crop of the whole recording. For one crop that fits all pieces together, the Stabilis window under Workspace → Workflow Integrations or the script "Stabilis - Update Ranges" (both need Resolve Studio) writes down all pieces in `~/Library/Application Support/Stabilis/ranges.json`:

```json
{"version": 1, "files": {"/path/C0001.MP4": {"ranges": [[300, 599], [700, 820]]}}}
```

The numbers are the first and last file frame of every piece. The real file has a few more fields, which the engine ignores. The engine then chooses one crop for all pieces of a file. If the part that Resolve names is not among them, because the clip was trimmed since, it is added. The pieces come from all timelines that used the file in the last 90 days, without those that use more than three quarters of it, unless it is the open timeline or the only one.

- **A frame outside the ranges** changes neither the crop nor the smoothing of the used parts. Away from them, stabilization is made weaker where the crop requires it. Right next to a used part, a frame that does not fit has its edge pixels repeated.
- **A changed file** is taken over only when nothing has been rendered for about two seconds, so that the crop does not change during playback or in the middle of a render.
- **The crop does not change while a clip plays.** It can happen that the first frames look like a constant speed and a later one shows that the speed changes. The first crop then stays, also when playback goes on after a stop, until the playhead has rested for two seconds and the same frame, or one more than three frames away, is drawn. A render that starts after that has the right crop from its first frame. Until then, frames that the first crop was not made for are stabilized less, and a few of them can have repeated pixels at the edges.
- **Frames set by hand** with "First frame used" and "Last frame used" replace all of this, except the switch.

The script "Stabilis - Stabilize Selected" (Resolve Studio) works without this file. It puts Stabilis into a Fusion composition on the selected clips and links those two parameters to the clip's in and out points.

## Resampling

The engine calculates the source position for a grid of points 16 pixels apart. The plugin interpolates between them with a smooth curve and resamples the frame once, with a Lanczos filter, on the GPU (Metal, on macOS) or on the CPU (on Windows and Linux). The step is purely geometric: it does not depend on the colour space, so log footage works like any other.

The engine is written in Rust and has no graphics code. The same engine drives the plugin and the command-line renderer `stabilis render`.

## Measured accuracy

These are our own measurements on a small set of clips. They show what was checked and how well it worked there. They do not prove how the plugin behaves with another camera, lens or mode.

| Camera, mode | Clips | What was checked |
|---|---|---|
| ZV-E1, Dynamic Active | 2 handheld, 25p, zoom lens | the model; one clip also as a render, in Resolve too |
| ZV-E1, Standard | 1 handheld, 25p, 4.8 seconds, very fast movement | the model |
| ZV-E1, Dynamic Active | 1 more clip, 25p, the lens is zoomed during the shot | renders of two parts |
| A7S III, Active | 2 handheld, 25p, one 35 mm lens; one of them also has a tripod part | the model and renders |
| A7S III, Active | 3 more, 25p, a 16–25 mm zoom and a 35 mm lens | renders |
| A7S III, Standard | 1 clip, 50p, a 12 mm lens without contacts | a render |
| A7C II, Active | 2 clips | how the gyro is mounted; one of them, at 85 mm, also as a render |

SteadyShot Off, Active on the ZV-E1 and all other bodies have not been measured.

### Does the model predict the picture?

**Method** (`eval/fidelity.py`, `eval/fit/bands.py`). Points are tracked in the picture from one frame to the next. The model predicts from the metadata alone where they should go. Nothing is smoothed or rendered. The model includes the gyro corrections described above. The table shows what is left of the movement after subtracting the prediction, as a part of the measured pitch and yaw movement: 0 is a perfect prediction. Above 1, correcting makes the picture worse than leaving it alone.

| Clip | 1–4 Hz | 4–12.5 Hz |
|---|---|---|
| ZV-E1, Standard | 0.04–0.12 | 0.01–0.19 |
| A7S III, Active, first clip | 0.07–0.16 | 0.11–0.25 |
| A7S III, Active, second clip | 0.09–0.19 | 0.06–0.18 |
| ZV-E1, Dynamic Active | 0.36–0.63 | 0.75–2.38 |

Each cell gives the lowest and highest value of the narrower bands inside it. The last row is the reason why fast movement is kept in Dynamic Active. Roll was between 0.04 and 0.43 in all three modes. Only the left and right quarter of the frame were tracked, so that a person in the middle does not count.

The gyro corrections were found on parts of the A7S III and Dynamic Active clips, so those rows are not fully independent. The Standard clip was not used for that.

**Every part of the model matters.** On 120 pairs of frames of a Dynamic Active clip, before the gyro correction was added, the typical error (median, UHD pixels) was:

| Model | Error |
|---|---|
| complete | 0.76 px |
| without the sensor shift | 2.44 px |
| without the capture window | 1.92 px |
| without the mesh | 1.07 px |
| without the bands | 0.87 px |
| without rolling shutter | 0.82 px |

### How steady is the result?

**Method** (`eval/shake.py --border 0.25`). The movement of the picture is measured in the source and in the render, in UHD pixels of the source, so a crop does not count as movement. *Shake* is movement faster than 1 Hz. *Sway* is slow movement, 0.15–1 Hz. *Jitter* is the unevenness from one frame to the next. All values are RMS. Smoothing was 0.5 s and the largest crop 1.3, the defaults.

**Version 0.2.0,** rendered with `stabilis render` on 28 December 2026. The crop was chosen for the measured frames only:

| Clip | Frames | Crop | Smoothing reduced in | Shake | Roll above 1 Hz | Sway | Jitter |
|---|---|---|---|---|---|---|---|
| A7S III, Active, 16–25 mm, calm | 400 | 1.062 | 0% | 1.04 → 0.46 px | 0.015° → 0.005° | 9.68 → 6.24 px | 0.59 → 0.23 px |
| A7S III, Active, 16–25 mm, strong shake | 400 | 1.300 | 22% | 35.40 → 19.13 px | 0.430° → 0.163° | 117.4 → 99.9 px | 10.28 → 3.76 px |
| A7S III, Active, 35 mm ¹ | 400 | 1.300 | 10% | 19.97 → 4.93 px | 0.089° → 0.029° | 118.0 → 80.6 px | 6.58 → 0.95 px |
| A7C II, Active, 85 mm | 264 | 1.300 | 44% | 39.39 → 18.23 px | 0.143° → 0.109° | 216.5 → 165.7 px | 15.11 → 3.77 px |
| ZV-E1, Dynamic Active, lens zoomed during the shot | 300 | 1.300 | 23% | 30.97 → 9.24 px | 0.198° → 0.045° | 116.7 → 84.3 px | 19.90 → 12.23 px |
| the same clip, a later part | 300 | 1.169 | 0% | 18.57 → 4.62 px | 0.015° → 0.007° | 97.5 → 50.6 px | 7.74 → 3.85 px |

¹ Measured in the right quarter of the picture only (`--side right`). A person dances at the left edge, and for a few frames the measurement followed them instead of the room.

**The first version,** rendered on 20 October 2026, on other clips. The path and the crop have been reworked since:

| Clip | Crop | Shake | Roll above 1 Hz | Sway | Jitter |
|---|---|---|---|---|---|
| ZV-E1, Dynamic Active, 876 frames | 1.146 | 1.42 → 0.81 px | 0.016° → 0.005° | 10.37 → 10.47 px | 0.81 → 0.67 px |
| A7S III, Active, first clip, 912 frames | 1.125 | 3.65 → 0.43 px | 0.012° → 0.004° | 7.62 → 4.34 px | 2.63 → 0.36 px |
| A7S III, Active, second clip, 264 calm frames | 1.077 | 0.32 → 0.15 px | 0.007° → 0.002° | 0.61 → 0.94 px | 0.90 → 0.31 px |
| A7S III, Active, on a tripod, 200 frames | 1.035 | 0.01 → 0.07 px | not measured | 0.02 → 0.07 px | 0.03 → 0.14 px |

How to read it:

- **Fast movement goes down, slow movement mostly stays.** At the default smoothing, slow movement is treated as intended. In one calm clip sway even went up a little.
- **At the crop limit much of the shake stays.** Four of the six new renders reached 1.3. There Stabilis reduces the smoothing in the strongest moments, so shake went down by about half in two of them. A higher Max zoom gives it more room.
- **On a tripod Stabilis adds a little noise** from the gyro, about a tenth of a pixel. Such shots do not need it.
- **What was tuned on what.** The two handheld A7S III rows contain only frames that were not used to find the gyro correction. The ZV-E1 clip was used for that, and also to choose the 4 Hz limit.
- **The Standard clip is not in the tables.** Its movement was so fast that it reached the crop limit, and that is the part that was changed most since October. Then the limit left only 0.1 s of smoothing for the whole clip, and shake went from 83 to 47 px.

**In Resolve.** One clip was rendered both on the Deliver page with the plugin and with `stabilis render`. The two agree frame by frame. The remaining difference (40.6 dB luma PSNR) is as large as the difference between Resolve and ffmpeg without any effect. In version 0.2.0 we repeated this with another clip, 120 frames of ProRes 422 HQ on both sides: 60.4 dB.

**A lens without contacts.** On the one A7S III clip with a 12 mm manual lens, shake went from 9.05 to 6.04 px and jitter from 4.86 to 3.14 px with the right focal length. Typing 11, 14.5 or 19 mm instead gave about the same result.

### What did not help

These ideas were tested on parts of the clips they had not been tuned on, and dropped:

- **A separate strength for every frequency band** instead of the 4 Hz limit (`eval/fit/weights.py`). It reduced the error by 6–19% on the parts it was tuned on, but raised it by 5% (Dynamic Active) and 20% (Active) on the others. How much of the predicted movement is in the picture changes from one part to the next, and a fixed curve cannot follow that.
- **A roll scale and a misalignment for the A7S III gyro.** They made the parts they had not been tuned on worse.
- **A correction of the focal length on the ZV-E1.** It made the second clip worse.

Three possible causes of jitter were ruled out on this footage: movement of the camera through space (about 0.1 mm per frame according to the accelerometer), rounding of the capture window to whole pixels, and errors in the time of the gyro and sensor samples.

## Limits

- **Only rotation is corrected.** The gyro does not measure how the camera moves through space. The up-and-down movement of walking can stay visible, and near objects still shift against the background.
- **Motion blur stays.** A frame that was blurred by a fast movement remains blurred when it is held still. A shorter shutter time helps.
- **The A7S III gyro correction is a compromise.** It was found with one 35 mm lens. Without it the model predicts fast movement 3–13% too strong and slow movement 3–9% too weak, and a single factor cannot fix both.
- **Lens stabilization (OSS).** A stabilized lens moves the picture itself, and some lenses do not write down how. The model cannot know then. If a lens does report it, Stabilis takes it into account, but we had no such clip to check this with. Record with OSS switched off.
- **Rotated clips** (vertical video that carries a rotation mark) are not supported.

## Credits

The camera model follows the Sony support in [Gyroflow](https://github.com/gyroflow/gyroflow) (GPL-3.0) by Adrian and Vladimir Pinchuk: the order of the steps, the units and signs of the sensor and lens shift, the lens curve, the correction mesh and the band table. The files are `src/core/gyro_source/sony.rs`, `src/core/gyro_source/splines.rs`, `src/core/stabilization/distortion_models/sony.rs`, `src/core/stabilization/cpu_undistort.rs` and `src/core/gpu/wgpu_undistort.wgsl`, at commit `d918ab3`. Parts of the code here are derived from these files.

The metadata is read with [telemetry-parser](https://github.com/AdrianEddy/telemetry-parser) (MIT or Apache-2.0), also by Adrian.

The gyro corrections, the path, the crop and the handling of Dynamic Active are our own, and so are their mistakes.
