# What DaVinci Resolve passes to an OpenFX plugin

These are measurements, not documentation from Blackmagic Design. They may help anyone who writes an OpenFX plugin for Resolve, above all a plugin that needs to know which frame of which file it is working on.

**How it was measured.** A probe plugin (`ofx/probe`) logged every property Resolve passed to it. The clips were synthetic: every frame carries its own number as a barcode (`tools/gen-test-clips`), so the probe could read from the picture which frame it had really been given. The log is `~/Library/Logs/Stabilis/probe.jsonl`, and `eval/probe_report.py` summarizes it. [probe-testing.md](probe-testing.md) explains how to repeat the measurements.

**Where it was measured.** Unless a section says otherwise: DaVinci Resolve Studio 21.1.0 (build 14), macOS 27.0.1, Apple M3 Ultra, 19 and 20 October 2026. The timeline was UHD 3840×2160 at 25 fps, rendered on the Deliver page to ProRes 422 Proxy. The free edition, the Mac App Store edition, Windows, Linux and Intel Macs were not measured.

## Summary

| | Edit and Color pages | Fusion page |
|---|---|---|
| File frame | `SrcFrame`, exact for effects on clips (see the [exception](#srcframe-is-not-always-a-file-frame)) | OFX time minus the start of the Source clip's frame range |
| Source file | `SrcFilePath`, at render | `SrcFilePath`, at render only |
| Picture | timeline size, after the Inspector transform | the source's own size, before the Inspector |
| The clip's in and out points | [timeline suite](#the-used-part-of-the-clip-28-december-2026), in OFX time | [timeline suite](#the-used-part-of-the-clip-28-december-2026), in OFX time; expressions can also link them to parameters |
| Page name | not passed | not passed |

The short names stand for `OfxImageEffectPropSrcFrame` and `OfxImageEffectPropSrcFilePath`, two of the properties Resolve adds to OpenFX. The page name would be `OfxImageEffectPropResolvePage` in the inArgs of `kOfxActionCreateInstance`, but those inArgs were NULL on every page.

## The host

These values are the same on all pages.

| Host property | Value |
|---|---|
| Name, version | `DaVinciResolve`, 21.1.0.14 |
| Multi-resolution | 0: the input and output images of an effect always have the same size |
| Tiles | 0 |
| Access to other frames of the clip | 1 |
| Contexts | filter, general, transition, generator |
| Bit depths | float, short, byte |
| GPU | Metal yes, OpenCL no, CUDA no |

At startup Resolve runs Load → Describe → Unload for every plugin and stores the result in `OFXPluginCacheV2.xml`. A new version of the binary is loaded only after Resolve is restarted.

At render Resolve passed no value for the sequential and interactive render status or for draft quality. A plugin therefore cannot tell the viewer from a Deliver render.

## Fusion page (19 October 2026)

| Case | Picture | OFX time | Compared with the barcode |
|---|---|---|---|
| UHD 25p on a 25p timeline | 3840×2160, render scale 1 | 0…499 | barcode = time (500 of 500) |
| UHD 50p on a 25p timeline | 3840×2160 | 0, 2, 4 … 998 | barcode = time (500 of 500) |
| UHD 23.976p on a 25p timeline | 3840×2160 | 0…478 (479 source frames for 500 timeline frames) | barcode = time (480 of 480 renders; the first frame was rendered twice) |
| UHD 25p with start timecode 10:00:00:00 | 3840×2160 | 0…499 | barcode = time: the timecode has no effect |
| HD 1920×1080 on a UHD timeline | **1920×1080** | 0…499 | barcode = time |
| UHD 25p trimmed to file frames 100–298 | 3840×2160 | 0…198 | **barcode = time + 100** |
| UHD 25p, Metal variant of the probe | Metal buffers (`MetalEnabled` = 1) | 0…499 | rendered file: 500 of 500 frames correct |

1. **Time on the Fusion page** is a frame number in units of the source, counted from the clip's in-point on the timeline, not from the start of the file. File frame = OFX time − `GlobalIn` of the MediaIn tool. For a clip that starts at file frame 100, MediaIn has `GlobalIn` = −100 (and `ClipTimeStart` = −100), and the composition's render range is 0…198.
   - **A plugin can work out this offset without a script.** At render, `kOfxImageEffectPropFrameRange` of the Source clip is `GlobalIn…GlobalOut+1`: −100…776 for a clip from frame 100 and −300…576 for a clip from frame 300, both of an 876-frame file. File frame = time − start of that range (measured 20 October 2026).
   - During `CreateInstance` the range is −2·10⁹, which means "unknown". Fusion reports no frame range for the effect instance or for the Output clip. `EffectDuration` was 877, the length of the file plus 1.
2. **Resolve's extra properties are mostly missing.** There is no page name and no `SrcFrame`. `SrcFilePath` is empty when the instance is created; at render it is there and names the right file.
3. **Resolution:** the picture has the source's native resolution, whatever the timeline resolution is.
4. **Metal:** a plugin that declares Metal support gets GPU buffers and Resolve's command queue. Copying on that queue works, without waiting for it and without releasing it.
5. **Number of renders:** the first frame is sometimes rendered twice, and the Metal variant rendered some frames several times (509 renders for 500 frames). Rendering has to be deterministic, with no state carried from frame to frame.
6. **From a script,** `comp.AddTool("ofx.<identifier>")`, `ConnectInput("Source", MediaIn1)`, `MediaOut1.ConnectInput("Input", …)` and `SetInput("<parameter>", …)` work. The names of the inputs are the names of the OFX clips and parameters.
7. **Expressions** (`Input.SetExpression`) work on an OFX parameter only if the parameter is animatable (`kOfxParamPropAnimates` = 1). On any other parameter the call silently does nothing. Expressions can use `comp.RenderStart` and `comp.RenderEnd`: `comp.RenderStart − MediaIn1.GlobalIn` and `comp.RenderEnd − MediaIn1.GlobalIn` are the file frames of the clip's first and last frame (100 and 298 for a clip of frames 100–298).
8. **Do not build a composition from a script under `comp.Lock()`.** It is visible on the Fusion page, but Deliver and the viewer on the Edit page skip it and show the untouched source: changes made while the composition is locked do not reach the timeline. Without `Lock()`, and with MediaOut connected last, the render is correct. Any later change to the graph, such as reconnecting MediaOut, repairs a composition that was broken this way.
9. **`AudioDisplay` tools** ("Left", "Right") are added by Resolve itself when a composition is opened on the Fusion page. A script must not mistake them for tools of the user.
10. **Frame-by-frame check.** A clip of file frames 300–599 got its composition from a script, was rendered on the Deliver page without opening the Fusion page, and was compared with `stabilis render --start 300 --count 300`.
    - At offset 0 the luma PSNR is 40.2 dB; one frame earlier or later it is 28–31 dB. Phase correlation finds a picture offset of 0.00 px.
    - The same part without any effect, Resolve against ffmpeg, gives 40.6 dB (Y), 45.6 dB (U) and 48.9 dB (V). The plugin against the command-line renderer gives 40.6, 45.5 and 48.7 dB.
    - So the whole difference comes from decoding and encoding in Resolve and in ffmpeg, not from the plugin.
11. **On a vertical timeline** (1080×1920, 28 December 2026, Resolve Studio 21.2.2) a UHD clip still reaches the plugin as 3840×2160, and the timeline shows it stabilized. This was looked at in the picture of the timeline, not compared frame by frame.

**What Stabilis does with this**

- **Frame:** on the Fusion page the plugin computes the file frame itself from the Source clip's range. The parameter `frame_offset` is only a manual correction (0 by default).
- **Crop range:** the script "Stabilis - Stabilize Selected" links the parameters `range_start` and `range_end` to the clip's in and out points with the expressions above, so the crop is chosen for the part that is on the timeline.

## Edit and Color pages (20 October 2026)

**How:** the probe on the barcode clips, and Stabilis on a real UHD 25p clip of 876 frames, on a UHD timeline and on HD and vertical copies of it. The effects were added by hand, because the scripting API could not add an OFX effect to a clip or a node on the Color page. Rendered on the Deliver page.

| Case | Result |
|---|---|
| Clip trimmed to start at frame 100 | `SrcFrame` = the barcode |
| UHD 50p on a 25p timeline | `SrcFrame` = the barcode; OFX time is 100 to 248 frames behind it |
| UHD 23.976p on a 25p timeline | `SrcFrame` = the barcode; OFX time runs up to 11 frames ahead of it |
| Start timecode 10:00:00:00 | `SrcFrame` = the barcode |
| Speed 50% | `SrcFrame` = the barcode (every frame twice); OFX time runs up to 99 frames ahead of it |
| HD on a UHD timeline | 3840×2160 picture: the whole source frame scaled to the timeline |
| Zoom 1.2 and a position offset in the Inspector (Edit and Color) | the picture arrives after the transform: the corners are cut off and the barcode cannot be read |
| Thumbnails | 288×162 with render scale 0.075, 208×117 with 0.054, 143×81 with 0.0372/0.0375, 92×46 with 0.024/0.021: the horizontal and vertical scale can differ |
| Stabilis on the real clip, UHD timeline | frame for frame the same as `stabilis render` with the crop chosen for the whole file: luma PSNR 40.2 dB at offset 0, 28–31 dB at ±1 frame |
| The same timeline in HD 1920×1080 | works; the picture matches the command-line render scaled to HD (33 dB) |
| The same timeline in vertical 1080×1920 | the Stabilis engine refuses it, because the timeline must have the clip's aspect ratio, and the picture is not stabilized |

1. **For an effect on a clip, `SrcFrame` is the exact file frame,** also with another frame rate, a start timecode or a speed change. OFX time is not. Two exceptions were seen: some timeline items pass a timeline frame ([below](#srcframe-is-not-always-a-file-frame)), and one 208×117 thumbnail showed file frame 0 while `SrcFrame` was 100, the clip's in-point.
2. **The page can be recognized by `SrcFrame`:** it is there on Edit and Color and missing on Fusion. Resolve 21.1 does not pass the page name.
3. **`SrcFilePath`:** an effect on a clip has it at render. The previews that Resolve makes while an effect is dragged over the timeline do not, and neither does an effect on a compound clip (measured on 28 December 2026 in Resolve Studio 21.2.2: `SrcFrame` counts the frames of the compound clip and the path is empty). The two cases look the same to a plugin, so Stabilis shows its strip there only when **Show clip info on the picture** is on. The path is byte for byte the clip's "File Path" property in the Media Pool, also with non-ASCII letters, so a script can match the two.
4. **Geometry:** the effect gets a picture of the timeline's size, after the Inspector transform, and is not told what the transform was. Stabilis assumes the whole source frame, scaled uniformly, and can check only the aspect ratio (tolerance 1%).
5. **The clip's in and out points are not among the properties** (the timeline suite has them, see [below](#the-used-part-of-the-clip-28-december-2026)). The range of the Source and Output clips is the whole file (0…875 for 876 frames), and `EffectDuration` is the length of the file.

**What Stabilis does with this**

- The usual way to use Stabilis is as an effect on the clip on the Edit page. A punch-in belongs on an Adjustment Clip above the clip, because that is applied after the effect.
- The engine chooses the crop for the part of the clip that the timeline suite names. An effect sees only its own clip, so a workflow integration or a menu script (both need Resolve Studio) can write down all parts of a file that are on the timeline; then all of them get the same crop.

### SrcFrame is not always a file frame

The log of the Stabilis plugin (not of the probe) shows five effect instances for which `SrcFrame` was not a frame of the file. They were logged between 21 November and 6 December 2026 in Resolve Studio. The log does not name the exact version; it was between 21.1 and 21.2.

| | Those instances | A normal effect on a clip |
|---|---|---|
| `SrcFilePath` | a real camera file of 264 frames | the clip's file |
| `SrcFrame` | 90000…90087, the same as the OFX time | a frame of the file |
| Range of the Source and Output clips | 0 to about 1.5 million | the whole file, here it would be 0…263 |
| `EffectDuration` | about 1.5 million | the length of the file |

At 25 fps, frame 90000 is timecode 01:00:00:00, the usual start of a timeline. So Resolve passed **the timeline frame** together with the path of a media file.

**It is a freeze frame.** On 28 December 2026 we set the speed of a clip with the effect to 0% in Resolve Studio 21.2.2, and got exactly these values: `SrcFrame` 90000 and up, and a source range of about 1.5 million frames. Nothing that Resolve passes says which frame of the file stands still. Whether other items behave the same, such as Adjustment Clips, has not been measured.

A freeze frame can still be stabilized from the inside: make a compound clip of the stabilized clip first, and freeze that. The clip inside is then rendered as usual, with its file frame in `SrcFrame`.

**This matters for a plugin that looks things up by frame number.** Checking only whether the frame is past the end of the file is not enough: on a timeline that starts at 00:00:00:00, or with a long file, a timeline frame can be a valid but wrong file frame. In all five instances the reported length gave it away: if the Source clip's range is far longer than the file, do not trust `SrcFrame`. Stabilis then leaves the picture as it is and shows its red strip. It does the same when `SrcFrame` is before the start of the file or more than about a second past its end.

## The used part of the clip (28 December 2026)

Measured in Resolve Studio 21.2.2 on macOS with the probe, at 25 fps: `getTimeBounds` of the standard `OfxTimeLineSuite`, called from the render action, returns the first and the last frame of the clip that are on the timeline. The unit is the OFX time of the render call, so on Edit and Color it is not the file frame when the frame rate or the speed differs.

| Clip | OFX time at the first tested frames | `SrcFrame` | `getTimeBounds` |
|---|---|---|---|
| 25p, file frames 100–198 | 103, 149, 195 | 103, 149, 195 | 100–198 |
| the same file again, frames 300–348 | 303, 324, 345 | the same | 300–348 |
| 50p, from file frame 200, 99 frames | 103, 149, 195 | 206, 298, 390 | 100–198 |
| 23.976p, from file frame 48, 103 frames | 54, 102, 150 | 50, 96, 142 | 50–152 |
| 25p that starts at timecode 10:00:00:00, frames 100–198 | 103, 149, 195 | the same | 100–198 |
| 25p at 200% speed, from file frame 100, 99 frames | 53, 99, 145 | 106, 198, 290 | 50–148 |
| 25p at 50% speed, from file frame 100, 99 frames | 203, 249, 295 | 101, 124, 147 | 200–298 |
| 25p backwards (−100%), file frames 198–100 | 304, 350, 396 | 195, 149, 103 | 301–399 |
| two clips with a cross dissolve of 20 frames | 203…, 302… | the same | 200–308 and 290–398: with the frames the transition uses |
| two clips inside a compound clip | 100, 150, 321 | the same | 100–198 and 300–348: the clip inside |
| Fusion page, 25p, file frames 100–198 | 3, 49, 95 | none | 0–98 |
| Fusion page, 50p, 99 frames on the timeline | 6, 98 | none | 0–196 |

- The Color page gave the same results for eight clips (trimmed, 50p, 23.976p, start timecode, HD, 50% speed).
- On the Deliver page three timelines were rendered in full, and every one of 1321 render calls had the range of its clip. One call was a frame past the end: OFX time 153 with the range 50–152, on the 23.976p clip.
- `getTime` fails on Edit and Color (status 5) and gives 0 on the Fusion page.
- Trimming a clip makes Resolve render the shown frame again at once, with the new range.
- With the render cache switched on, only frames that were not cached before are rendered again after a trim. When a clip was made 40 frames longer, Resolve rendered about 20 new frames. An effect whose picture depends on the used part then has old and new frames side by side in the cache.
- On the Fusion page the range stays that of the clip when the render range of the composition is changed.
- An effect on a multicam clip gets an empty `SrcFilePath`, like one on a compound clip.

### From OFX time to file frames

On the Edit and Color pages, the frame range of the Source clip (`kOfxImageEffectPropFrameRange`) is **the whole file at the speed of the clip**, in OFX time:

| Clip, on a timeline with 25 fps | Frames of the file | Source range |
|---|---|---|
| 25p | 500 | 0–499 |
| 50p | 1000 | 0–499 |
| 23.976p | 480 | 0–499 |
| 25p at 200%, 50%, −100% | 500 | 0–249, 0–999, 0–499 |
| 50p at 200%, 50%, −100% | 1000 | 0–249, 0–999, 0–499 |
| 23.976p at 150% | 480 | 0–332 |
| 25p at 133.3% | 500 | 0–374 |
| 50p with the clip attribute "25 fps" | 1000 | 0–999 |
| 25p with the clip attribute "24 fps" | 500 | 0–519 |

So with `k` = frames of the file / length of the range, the file frame at time `t` is about `(t − start) · k`. For a clip that plays backwards it is `(end − t) · k`. In 2624 render calls at constant speed, this was never more than 2.4 file frames away from `SrcFrame`. The time can be one step past the end of the used part.

**When the speed changes during the clip,** this does not hold: the range is then as long as the whole speed curve, and `SrcFrame` follows the curve. Five clips with speed changes were tens of frames off, except where the curve happens to cross the straight line.

Stabilis uses this to choose its crop for the used part (`crates/ffi/src/used.rs`). It compares the calculated frame with `SrcFrame`, so it finds out in which direction a clip plays and whether its speed changes. **One frame is not always enough for that:** all speed curves start at the first frame of the file and end at the last one, and in the middle of the file forwards and backwards show the same frame.

Not measured: Adjustment Clips, the free edition, Windows and Linux. For Windows, the authors of another plugin report the same behaviour of `getTimeBounds`; for Linux nobody has.

## Changing parameters from the plugin (28 December 2026)

Measured in Resolve Studio 21.2.2 with a throwaway test effect and with Stabilis:

- On the Edit page, a plugin can set the value of a string parameter and can grey out (`kOfxParamPropEnabled`), hide and show (`kOfxParamPropSecret`) its fields, when the instance is created and from the render action. The Inspector follows.
- On the Fusion page, a string value set from the render action arrives in the tool's input.
- `paramSetValue` calls the plugin back with `kOfxActionInstanceChanged` (reason `OfxChangePluginEdited`) on the same thread before it returns, also during a render. A plugin that holds a lock at that moment can block itself.
- Enabled and secret are not saved with the project: a new instance starts with what the plugin described.

## Not measured yet

- Which timeline items besides freeze frames get a timeline frame in `SrcFrame`: Adjustment Clips, subclips, timeline-level nodes on the Color page.
- Trimming a clip after its Fusion composition was made (whether the expressions and `GlobalIn` follow), slip and blade edits.
- The order of an effect on the Edit page relative to the nodes on the Color page.
- Proxies, optimized media, Timeline Proxy Mode, render scale during playback, background rendering, Quick Export.
- The free edition and the Mac App Store edition of Resolve.
- Whether a field that is hidden from the render action also disappears on the Fusion and Color pages, and how undo treats values that a plugin sets.

## Practical note

To restart Resolve from a script, call `resolve.Quit()` and then run `open -a "/Applications/DaVinci Resolve/DaVinci Resolve.app"`.
