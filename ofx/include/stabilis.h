// SPDX-License-Identifier: GPL-3.0-or-later
// C ABI of the Stabilis engine (crates/ffi). Keep in sync with crates/ffi/src/lib.rs.
#pragma once

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

#define STABILIS_OK 0
#define STABILIS_ERROR 1
#define STABILIS_ERROR_FILE 2   // the source file cannot be read now; another try later may succeed
#define STABILIS_ERROR_SHAPE 3  // the picture has another shape than the clip

typedef struct StabilisClip StabilisClip;

typedef struct StabilisParams {
    double smoothing_s;   // Gaussian smoothing of the camera path, seconds
    double max_zoom;      // largest crop allowed
    double fps;           // frame rate the host reports, on Resolve's Edit page that of the timeline:
                          // tells which speeds are usual, and stands in for a file that records none
    double video_width;   // recorded frame size, pixels
    double video_height;
    int first_frame;      // file frames (inclusive) the framing and crop are chosen for;
    int last_frame;       // negative = start/end of the file. Both negative: the parts that the
                          // timeline ranges file lists and the one in StabilisUse, or the whole
                          // file if neither is known
    double focal_length_mm;  // focal length for a lens that records none (no electronic contacts);
                             // 0 = none. A focal length recorded in the file always wins
} StabilisParams;

// What the host says in one render call about the part of the clip that is on the timeline.
// All times are in its unit, which is not the file frame if the frame rate or the speed differs.
typedef struct StabilisUse {
    double time;    // the rendered frame
    double first;   // first and last frame of the clip that are used
    double last;
    double start;   // frame range of the source clip: the whole file
    double end;
    int src_frame;  // the file frame shown at `time`. Negative if the host does not say: then the
                    // time counts file frames from `start` (Resolve's Fusion page)
} StabilisUse;

const char* stabilis_version(void);

// Message of the last failed call on this thread, a sentence for the user
// (valid until the next call on it), and its status code.
const char* stabilis_last_error(void);
int stabilis_last_error_code(void);

// Opens (or takes from the cache) a clip and its stabilized path. NULL on failure.
// `used` is NULL if the host says nothing about the used part.
const StabilisClip* stabilis_open(const char* path, const StabilisParams* params, const StabilisUse* used);
// Whether the crop of a clip that was opened with `used` still fits what the host says in another
// render call. If not (0), the frame is used, but the crop was not chosen for it: the speed changes
// during the clip, and the first frame did not show it. The engine remembers this for the whole
// session. Open the clip again, with any frame, but not before a pause between renders, because the
// crop changes then. (Exception: if the ranges file has only a part of this clip, a frame in that
// part gives the old crop again.) Until then, shaky frames outside the chosen part are stabilized much less, and
// at the edges of a few of them the outermost pixels can be repeated.
int stabilis_covers(const StabilisClip* clip, const StabilisUse* used);
void stabilis_close(const StabilisClip* clip);

int stabilis_frame_count(const StabilisClip* clip);
double stabilis_zoom(const StabilisClip* clip);
// Frame rate the path was planned with: the file's own when it records one.
double stabilis_fps(const StabilisClip* clip);

// What Stabilis knows about the clip and chose for it, a few lines of text for the user
// (valid as long as the handle).
const char* stabilis_describe(const StabilisClip* clip);

// The focal length that a file records, for the user: "35 mm", "20–25 mm" if the lens was
// zoomed, "" if it records none. NULL while the file has not been read (stabilis_open reads it,
// also when it then refuses the clip). Does not read the file. Valid until the next call on
// this thread.
const char* stabilis_recorded_focal_length(const char* path);

// Version of the timeline ranges file in use (ranges.json, written by the Stabilis workflow
// integration or script; ofx/shell/platform.h lists where it is; 0 if there is none). A clip opened with
// automatic ranges is out of date when this changes. A new version is taken over only when this
// has not been called for about 2 s: call it for every rendered frame, so that a crop does not
// change during a render. If a single frame can take longer than that, the caller must keep the old
// version until the render is over.
long long stabilis_ranges_stamp(void);
// Number of file frames the crop was chosen for.
int stabilis_analysis_frames(const StabilisClip* clip);

// Warp map grid: cols × rows points including one ring beyond every edge. Grid
// point (i, j) sits at output position (step·(i − 1) + step/2, step·(j − 1) + step/2),
// continuous coordinates with y down and pixel centres at +0.5.
int stabilis_grid(const StabilisClip* clip, int step, int* cols, int* rows);

// For every grid point (row-major), the recorded-frame position to sample: two floats,
// continuous coordinates, y down. `out` must hold 2·cols·rows floats. A frame before the
// start or past the end of the clip gets the map of the first or last one.
int stabilis_map(const StabilisClip* clip, int frame, int step, float* out, size_t len);

#if !defined(__APPLE__)
// Text for the strip across the picture (ofx/shell/banner.h), drawn with a font that is built into
// the engine: `title` bold and `size` pixels high, below it `message` in a regular font of
// 0.8 × size. A "\n" starts a new line and long lines are wrapped between words. Keeps `margin`
// free on the left and right and `pad` above and below. Writes how much of every pixel the ink
// covers (0–255) to `coverage`, `width` bytes per row, top row first, without gaps; `len` must be
// at least width × max_height. Returns the height that is needed, in rows. A longer text is cut off
// at `max_height`. Returns 0 if nothing can be drawn.
int stabilis_text_strip(const char* title, const char* message, int width, int max_height, double size, double margin,
                        double pad, unsigned char* coverage, size_t len);
#endif

#ifdef __cplusplus
}
#endif
