// SPDX-License-Identifier: GPL-3.0-or-later
// Stabilis OpenFX plugin: stabilizes a clip from the motion metadata in its
// source file. The engine (Rust, crates/ffi) reads the file Resolve names in
// OfxImageEffectPropSrcFilePath, plans the virtual camera path and returns a
// warp map per frame; the plugin resamples the image on the GPU (Metal) or,
// when the host hands over CPU buffers, on the CPU.
//
// Frame index: as an effect on the Edit and Color pages, Resolve passes the
// file frame itself (OfxImageEffectPropSrcFrame; exact also for trims, other
// frame rates and speed changes). On the Fusion page it does not; there the OFX
// time counts from the clip's in-point and the source clip's frame range starts
// at MediaIn's GlobalIn, so the file frame is time − range start. The
// "frame_offset" parameter is a manual correction on top (normally 0).
// Geometry: Fusion hands over the source at its own resolution. Edit and Color
// hand over the timeline-sized picture after the Inspector transform, so the
// clip must not be zoomed or moved there, and the timeline must have the clip's
// aspect ratio (the engine refuses others).
// The crop is chosen for the part of the clip that is on the timeline, which
// Resolve gives in the timeline suite, and for all other pieces of the file that
// the Stabilis workflow integration has written to
// ~/Library/Application Support/Stabilis/ranges.json; for the whole file if
// neither is known, or if "whole_file" is on. With range_start…range_end at
// another value than −1, it is chosen for those file frames, unless
// "whole_file" is on. Frames outside the used ones change neither the crop nor
// the smoothing of the used ones.
// When a clip cannot be stabilized, the picture passes through with a red strip
// at the top that says why; it shows in renders too, instead of a clip that is
// silently not stabilized. Without a source file path (effect previews in
// Resolve) the picture passes through unchanged. Details go to
// ~/Library/Logs/Stabilis/stabilis.log.

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <ctime>
#include <deque>
#include <memory>
#include <mutex>
#include <new>
#include <string>
#include <utility>
#include <vector>

#include "banner.h"
#include "ofxCore.h"
#include "ofxGPURender.h"
#include "ofxImageEffect.h"
#include "ofxTimeLine.h"
#include "platform.h"
#include "resolve_ext.h"
#include "stabilis.h"
#include "warp.h"
#include "warp_cpu.h"

#ifndef STABILIS_COMMIT
#define STABILIS_COMMIT "development build"
#endif

namespace {

namespace platform = stabilis::platform;

constexpr const char* kPluginId = "io.github.hocide.stabilis";
constexpr int kGridStep = 16;
// The row that shows the focal length from the file, and the field for entering one
constexpr const char* kRecordedFocalLength = "recorded_focal_length";
constexpr const char* kFocalLength = "focal_length";
constexpr const char* kNotReadYet = "not read yet";

OfxHost* g_host = nullptr;
const OfxPropertySuiteV1* g_prop = nullptr;
const OfxImageEffectSuiteV1* g_effect = nullptr;
const OfxParameterSuiteV1* g_param = nullptr;
const OfxTimeLineSuiteV1* g_timeline = nullptr;  // null if the host has none

std::mutex g_log_mutex;

void log_line(const char* fmt, ...) {
    std::lock_guard<std::mutex> lock(g_log_mutex);
    static FILE* file = [] {
        const std::string folder = platform::log_folder();
        if (folder.empty()) return static_cast<FILE*>(nullptr);
        const std::string path = folder + "/stabilis.log";
        // Keep the log fit to send: a long one moves aside once per session, and so does
        // one from a test version before 0.2.0 (no timestamps, whole paths of the clips)
        bool aside = platform::file_stamp(path).size > 4 * 1024 * 1024;
        if (FILE* old = platform::open_file(path, "r")) {
            const int first = fgetc(old);
            aside = aside || (first != EOF && !isdigit(first));
            fclose(old);
        }
        if (aside) platform::move_file(path, folder + "/stabilis.old.log");
        return platform::open_file(path, "a");
    }();
    if (!file) return;
    const time_t now = time(nullptr);
    struct tm local {};
    char stamp[32] = "";
    if (platform::local_time(now, &local)) strftime(stamp, sizeof stamp, "%Y-%m-%d %H:%M:%S", &local);
    fprintf(file, "%s  ", stamp);
    va_list args;
    va_start(args, fmt);
    vfprintf(file, fmt, args);
    va_end(args);
    fputc('\n', file);
    fflush(file);
}

using Clock = std::chrono::steady_clock;

struct Instance {
    std::mutex mutex;
    const StabilisClip* clip = nullptr;
    std::string key;
    std::string last_error;
    int last_error_code = STABILIS_OK;
    Clock::time_point failed_at{};  // when the file could not be read (it is tried again later)
    Clock::time_point rendered_at{};  // the last picture with `clip`, and its time in the host
    double rendered_time = -1e30;
    Clock::duration pace{};  // time between the last two pictures that followed each other
    bool outdated = false;  // the crop of `clip` was chosen for the wrong part
    long long ranges_stamp = 0;  // version of the ranges file that `clip` was opened with
    std::string ranges;  // frame ranges last logged (diagnostics)
    std::string render;  // render geometry last logged (diagnostics)
    std::string refusal;  // reason last logged
    int logged_frames = 0;
    // What the Inspector shows about the focal length. It has a lock of its own, never held
    // during a call: `mutex` is held while a file is read, and Resolve's interface must not wait.
    std::mutex focal_length_mutex;
    std::string focal_length_text = kNotReadYet;
    bool focal_length_recorded = false;
};

Instance* instance_of(OfxImageEffectHandle effect) {
    OfxPropertySetHandle props = nullptr;
    void* data = nullptr;
    if (g_effect->getPropertySet(effect, &props) == kOfxStatOK)
        g_prop->propGetPointer(props, kOfxPropInstanceData, 0, &data);
    return static_cast<Instance*>(data);
}

double param_double(OfxImageEffectHandle effect, const char* name, double time, double fallback) {
    OfxParamSetHandle params = nullptr;
    OfxParamHandle param = nullptr;
    double value = fallback;
    if (g_effect->getParamSet(effect, &params) == kOfxStatOK &&
        g_param->paramGetHandle(params, name, &param, nullptr) == kOfxStatOK)
        g_param->paramGetValueAtTime(param, time, &value);
    return value;
}

int param_int(OfxImageEffectHandle effect, const char* name, double time, int fallback) {
    OfxParamSetHandle params = nullptr;
    OfxParamHandle param = nullptr;
    int value = fallback;
    if (g_effect->getParamSet(effect, &params) == kOfxStatOK &&
        g_param->paramGetHandle(params, name, &param, nullptr) == kOfxStatOK)
        g_param->paramGetValueAtTime(param, time, &value);
    return value;
}

bool param_bool(OfxImageEffectHandle effect, const char* name, double time) {
    return param_int(effect, name, time, 0) != 0;
}

void set_hidden(OfxPropertySetHandle param, bool hidden) {
    int now = 0;
    if (g_prop->propGetInt(param, kOfxParamPropSecret, 0, &now) != kOfxStatOK || (now != 0) != hidden)
        g_prop->propSetInt(param, kOfxParamPropSecret, 0, hidden ? 1 : 0);
}

// Shows in the Inspector what the file says about the focal length, and hides the field for
// entering one when it would be ignored. The row is only shown, never read: a copied effect
// brings along the text of another clip until the first picture. Changes only what differs,
// because Resolve takes every change for an edit. The host answers a new value with
// kOfxActionInstanceChanged before it returns, so no lock may be held here.
void show_focal_length(OfxImageEffectHandle effect, const std::string& text, bool recorded) {
    OfxParamSetHandle params = nullptr;
    OfxParamHandle row = nullptr, field = nullptr;
    OfxPropertySetHandle row_props = nullptr, field_props = nullptr;
    if (g_effect->getParamSet(effect, &params) != kOfxStatOK ||
        g_param->paramGetHandle(params, kRecordedFocalLength, &row, &row_props) != kOfxStatOK ||
        g_param->paramGetHandle(params, kFocalLength, &field, &field_props) != kOfxStatOK)
        return;
    char* shown = nullptr;
    if (g_param->paramGetValue(row, &shown) != kOfxStatOK || !shown || text != shown)
        g_param->paramSetValue(row, text.c_str());
    if (field_props) set_hidden(field_props, recorded);
}

void show_focal_length(OfxImageEffectHandle effect, Instance* inst) {
    std::string text;
    bool recorded = false;
    {
        std::lock_guard<std::mutex> lock(inst->focal_length_mutex);
        text = inst->focal_length_text;
        recorded = inst->focal_length_recorded;
    }
    show_focal_length(effect, text, recorded);
}

// Defines a parameter with its texts; null if the host refuses.
OfxPropertySetHandle define_param(OfxParamSetHandle params, const char* type, const char* name, const char* label,
                                  const char* hint, const char* parent = nullptr) {
    OfxPropertySetHandle p = nullptr;
    if (g_param->paramDefine(params, type, name, &p) != kOfxStatOK || !p) return nullptr;
    g_prop->propSetString(p, kOfxPropLabel, 0, label);
    g_prop->propSetString(p, kOfxParamPropScriptName, 0, name);
    if (hint) g_prop->propSetString(p, kOfxParamPropHint, 0, hint);
    if (parent) g_prop->propSetString(p, kOfxParamPropParent, 0, parent);
    return p;
}

// `display_max` > 0 narrows the slider below `max`.
bool define_double(OfxParamSetHandle params, const char* name, const char* label, const char* hint, double def,
                   double min, double max, double display_max = 0.0) {
    OfxPropertySetHandle p = define_param(params, kOfxParamTypeDouble, name, label, hint);
    if (!p) return false;
    g_prop->propSetDouble(p, kOfxParamPropDefault, 0, def);
    g_prop->propSetDouble(p, kOfxParamPropMin, 0, min);
    g_prop->propSetDouble(p, kOfxParamPropMax, 0, max);
    g_prop->propSetDouble(p, kOfxParamPropDisplayMin, 0, min);
    g_prop->propSetDouble(p, kOfxParamPropDisplayMax, 0, display_max > 0.0 ? display_max : max);
    g_prop->propSetInt(p, kOfxParamPropAnimates, 0, 0);
    return true;
}

// Integer parameter; animatable, because Fusion accepts expressions only on animatable inputs.
bool define_int(OfxParamSetHandle params, const char* name, const char* label, const char* hint, int def,
                const char* parent) {
    OfxPropertySetHandle p = define_param(params, kOfxParamTypeInteger, name, label, hint, parent);
    if (!p) return false;
    g_prop->propSetInt(p, kOfxParamPropDefault, 0, def);
    g_prop->propSetInt(p, kOfxParamPropAnimates, 0, 1);
    return true;
}

bool define_bool(OfxParamSetHandle params, const char* name, const char* label, const char* hint) {
    OfxPropertySetHandle p = define_param(params, kOfxParamTypeBoolean, name, label, hint);
    if (!p) return false;
    g_prop->propSetInt(p, kOfxParamPropDefault, 0, 0);
    g_prop->propSetInt(p, kOfxParamPropAnimates, 0, 0);
    return true;
}

// A row that only shows a text. It is not part of the project and changing it is no edit,
// as far as the host respects that.
bool define_text(OfxParamSetHandle params, const char* name, const char* label, const char* hint, const char* def) {
    OfxPropertySetHandle p = define_param(params, kOfxParamTypeString, name, label, hint);
    if (!p) return false;
    g_prop->propSetString(p, kOfxParamPropStringMode, 0, kOfxParamStringIsLabel);
    g_prop->propSetString(p, kOfxParamPropDefault, 0, def);
    for (const char* off : {kOfxParamPropAnimates, kOfxParamPropPersistant, kOfxParamPropEvaluateOnChange,
                            kOfxParamPropCanUndo})
        g_prop->propSetInt(p, off, 0, 0);
    return true;
}

OfxStatus describe(OfxImageEffectHandle effect) {
    OfxPropertySetHandle props = nullptr;
    if (g_effect->getPropertySet(effect, &props) != kOfxStatOK || !props) return kOfxStatFailed;
    g_prop->propSetString(props, kOfxPropLabel, 0, "Stabilis");
    g_prop->propSetString(props, kOfxImageEffectPluginPropGrouping, 0, "Stabilis");
    g_prop->propSetString(props, kOfxPropPluginDescription, 0,
                          "Stabilizes clips from Sony cameras with the gyro data recorded in the file. Put it on the "
                          "original camera clip. On the Edit and Color pages, do not zoom or move that clip in the "
                          "Inspector: use an Adjustment Clip above it.");
    // Files in the bundle's Resources folder, named after the plugin like those of other effects
    g_prop->propSetString(props, kOfxPropIcon, 0, "io.github.hocide.stabilis.svg");
    g_prop->propSetString(props, kOfxPropIcon, 1, "io.github.hocide.stabilis.png");
    int version[3] = {0, 0, 0};
    sscanf(stabilis_version(), "%d.%d.%d", &version[0], &version[1], &version[2]);
    g_prop->propSetIntN(props, kOfxPropVersion, 3, version);
    g_prop->propSetString(props, kOfxPropVersionLabel, 0, stabilis_version());
    g_prop->propSetString(props, kOfxImageEffectPropSupportedContexts, 0, kOfxImageEffectContextFilter);
    g_prop->propSetString(props, kOfxImageEffectPropSupportedContexts, 1, kOfxImageEffectContextGeneral);
    g_prop->propSetString(props, kOfxImageEffectPropSupportedPixelDepths, 0, kOfxBitDepthFloat);
    g_prop->propSetString(props, kOfxImageEffectPluginRenderThreadSafety, 0, kOfxImageEffectRenderInstanceSafe);
    g_prop->propSetInt(props, kOfxImageEffectPluginPropHostFrameThreading, 0, 0);
    g_prop->propSetInt(props, kOfxImageEffectPropSupportsTiles, 0, 0);
    g_prop->propSetInt(props, kOfxImageEffectPropTemporalClipAccess, 0, 0);
    g_prop->propSetString(props, kResolvePropNoSpatialAwareness, 0, "false");
#if defined(__APPLE__)
    g_prop->propSetString(props, kOfxImageEffectPropMetalRenderSupported, 0, "true");
#endif
    return kOfxStatOK;
}

OfxStatus describe_in_context(OfxImageEffectHandle effect) {
    for (const char* name : {kOfxImageEffectSimpleSourceClipName, kOfxImageEffectOutputClipName}) {
        OfxPropertySetHandle clip = nullptr;
        if (g_effect->clipDefine(effect, name, &clip) != kOfxStatOK || !clip) return kOfxStatFailed;
        g_prop->propSetString(clip, kOfxImageEffectPropSupportedComponents, 0, kOfxImageComponentRGBA);
    }
    OfxParamSetHandle params = nullptr;
    if (g_effect->getParamSet(effect, &params) != kOfxStatOK || !params) return kOfxStatFailed;
    bool ok = define_double(params, "smoothing", "Smoothing (s)",
                            "How long camera motion is averaged over. Higher is steadier. 0 leaves the camera's own "
                            "motion.",
                            0.5, 0.0, 3.0);
    ok &= define_double(params, "max_zoom", "Max zoom",
                        "Largest magnification allowed to hide the moving edges (1.3 = 30%). Only as much as the clip "
                        "needs is used. Where even this is not enough, smoothing is reduced for that moment.",
                        1.3, 1.0, 2.0);
    ok &= define_bool(params, "whole_file", "Same zoom for the whole file",
                      "Normally the zoom fits the part of the clip that is on the timeline. If you cut one shot into "
                      "pieces and the picture changes its size at a cut, switch this on for all of them. The zoom can "
                      "then be larger.");
    ok &= define_text(params, kRecordedFocalLength, "Focal length",
                      "The focal length that the lens reported to the camera. A range means that the lens was zoomed "
                      "during the recording. It is read from the file when the clip is shown.",
                      kNotReadYet);
    ok &= define_double(params, kFocalLength, "Lens focal length (mm)",
                        "Only for a lens that does not report its focal length (manual lens, simple adapter): the value "
                        "marked on the lens. Ignored when the clip records a focal length.",
                        0.0, 0.0, 1000.0, 135.0);
    ok &= define_bool(params, "show_info", "Show clip info on the picture",
                      "Shows camera, lens, SteadyShot mode and the chosen zoom at the top of the picture. Switch it off "
                      "before rendering: the strip is rendered too.");
    OfxPropertySetHandle group = define_param(params, kOfxParamTypeGroup, "advanced", "Advanced", nullptr);
    if (group) g_prop->propSetInt(group, kOfxParamPropGroupOpen, 0, 0);
    ok &= define_int(params, "range_start", "First frame used",
                     "First frame of the source file the zoom is chosen for. -1 in both fields: the part of the clip "
                     "that is on the timeline, and all other parts of the file that the Stabilis window or script "
                     "noted. No effect while \"Same zoom for the whole file\" is on.",
                     -1, "advanced");
    ok &= define_int(params, "range_end", "Last frame used",
                     "Last frame of the source file the zoom is chosen for. -1 = up to the end of the file.", -1,
                     "advanced");
    ok &= define_int(params, "frame_offset", "Frame offset",
                     "Shifts the motion data against the picture by this many frames. Normally 0.", 0, "advanced");
    return ok && group ? kOfxStatOK : kOfxStatFailed;
}

double clip_frame_rate(OfxImageEffectHandle effect) {
    OfxImageClipHandle clip = nullptr;
    OfxPropertySetHandle props = nullptr;
    double fps = 0.0;
    if (g_effect->clipGetHandle(effect, kOfxImageEffectSimpleSourceClipName, &clip, &props) == kOfxStatOK && props)
        g_prop->propGetDouble(props, kOfxImageEffectPropFrameRate, 0, &fps);
    if (!(fps > 0.0)) {
        OfxPropertySetHandle effect_props = nullptr;
        if (g_effect->getPropertySet(effect, &effect_props) == kOfxStatOK && effect_props)
            g_prop->propGetDouble(effect_props, kOfxImageEffectPropFrameRate, 0, &fps);
    }
    return fps > 0.0 ? fps : 25.0;
}

std::string range_text(OfxPropertySetHandle props, const char* name) {
    double r[2] = {0.0, 0.0};
    if (!props || g_prop->propGetDoubleN(props, name, 2, r) != kOfxStatOK) return "-";
    char buf[96];
    snprintf(buf, sizeof buf, "%g..%g", r[0], r[1]);
    return buf;
}

bool source_range(OfxImageEffectHandle effect, double range[2]) {
    OfxImageClipHandle clip = nullptr;
    OfxPropertySetHandle props = nullptr;
    return g_effect->clipGetHandle(effect, kOfxImageEffectSimpleSourceClipName, &clip, &props) == kOfxStatOK && props &&
           g_prop->propGetDoubleN(props, kOfxImageEffectPropFrameRange, 2, range) == kOfxStatOK;
}

// What the host says about the part of the clip that is on the timeline. `src_frame` is negative
// on the Fusion page. False if the host does not know the part.
bool used_part(OfxImageEffectHandle effect, double time, int src_frame, StabilisUse* use) {
    double range[2] = {0.0, 0.0};
    if (!g_timeline || !source_range(effect, range)) return false;
    *use = StabilisUse{time, 0.0, 0.0, range[0], range[1], src_frame};
    return g_timeline->getTimeBounds(effect, &use->first, &use->last) == kOfxStatOK;
}

// Logs the frame ranges the host reports at render time whenever they change. `use` may be null.
void log_ranges(Instance* inst, OfxImageEffectHandle effect, double time, const StabilisUse* use) {
    OfxPropertySetHandle effect_props = nullptr, src_props = nullptr, dst_props = nullptr;
    OfxImageClipHandle clip = nullptr;
    g_effect->getPropertySet(effect, &effect_props);
    g_effect->clipGetHandle(effect, kOfxImageEffectSimpleSourceClipName, &clip, &src_props);
    g_effect->clipGetHandle(effect, kOfxImageEffectOutputClipName, &clip, &dst_props);
    if (!effect_props || !src_props || !dst_props) return;
    double duration = -1.0, src_rate = -1.0, src_unmapped_rate = -1.0;
    g_prop->propGetDouble(effect_props, kOfxImageEffectInstancePropEffectDuration, 0, &duration);
    g_prop->propGetDouble(src_props, kOfxImageEffectPropFrameRate, 0, &src_rate);
    g_prop->propGetDouble(src_props, kOfxImageEffectPropUnmappedFrameRate, 0, &src_unmapped_rate);
    char used[64] = "-", buf[512];
    if (use) snprintf(used, sizeof used, "%g..%g", use->first, use->last);
    snprintf(buf, sizeof buf,
             "used %s; effect range %s, duration %g; source range %s, unmapped %s, rate %g/%g; output range %s, "
             "unmapped %s",
             used,
             range_text(effect_props, kOfxImageEffectPropFrameRange).c_str(), duration,
             range_text(src_props, kOfxImageEffectPropFrameRange).c_str(),
             range_text(src_props, kOfxImageEffectPropUnmappedFrameRange).c_str(), src_rate, src_unmapped_rate,
             range_text(dst_props, kOfxImageEffectPropFrameRange).c_str(),
             range_text(dst_props, kOfxImageEffectPropUnmappedFrameRange).c_str());
    std::lock_guard<std::mutex> lock(inst->mutex);
    if (inst->ranges == buf) return;
    inst->ranges = buf;
    log_line("time %g: %s", time, buf);
}

// Start of the source clip's frame range. On the Fusion page it is MediaIn's
// GlobalIn (−100 for a clip whose in-point is file frame 100); Fusion reports
// −2e9 while the input is unknown.
double source_range_start(OfxImageEffectHandle effect) {
    double r[2] = {0.0, 0.0};
    source_range(effect, r);
    return r[0] > -1e9 ? r[0] : 0.0;
}

// Whether SrcFrame counts the frames of this file. For a freeze frame Resolve
// passes the frame of the timeline (90000 = 01:00:00:00) and a source range of
// 1.5 million frames, so nothing tells which frame of the file stands still.
bool is_file_frame(OfxImageEffectHandle effect, int src_frame, const StabilisClip* clip) {
    const double frames = stabilis_frame_count(clip);
    if (src_frame < 0 || src_frame >= frames + std::max(1.0, stabilis_fps(clip))) return false;
    double r[2] = {0.0, 0.0};
    return !source_range(effect, r) || r[1] - r[0] < std::max(1e6, 2.0 * frames);
}

// Logs the first renders of an instance and every change of its geometry:
// what the host passes on each page (diagnostics for the Edit and Color pages).
void log_render(Instance* inst, double time, bool has_src_frame, int src_frame, int frame, const OfxRectI& bounds,
                const double scale[2], const StabilisParams& params) {
    char geometry[256];
    snprintf(geometry, sizeof geometry, "%s, image %d,%d..%d,%d, scale %g/%g, video %.0fx%.0f, crop %d..%d",
             has_src_frame ? "Edit/Color" : "Fusion", bounds.x1, bounds.y1, bounds.x2, bounds.y2, scale[0], scale[1],
             params.video_width, params.video_height, params.first_frame, params.last_frame);
    std::lock_guard<std::mutex> lock(inst->mutex);
    if (inst->logged_frames >= 5 && inst->render == geometry) return;
    ++inst->logged_frames;
    inst->render = geometry;
    if (has_src_frame)
        log_line("render time %g: SrcFrame %d → frame %d; %s", time, src_frame, frame, geometry);
    else
        log_line("render time %g: no SrcFrame → frame %d; %s", time, frame, geometry);
}

struct ImageInfo {
    void* data = nullptr;  // the lower left pixel
    OfxRectI bounds{};
    int row_bytes = 0;  // from a row to the one above it: negative if the top row comes first in memory
    char* depth = nullptr;
    char* components = nullptr;
    bool ok = false;  // the processor path can use it
};

bool rows_hold_the_width(const ImageInfo& image) {
    return std::abs((long long)image.row_bytes) >= 16LL * (image.bounds.x2 - image.bounds.x1);
}

ImageInfo image_info(OfxPropertySetHandle h) {
    ImageInfo info;
    if (!h) return info;
    g_prop->propGetPointer(h, kOfxImagePropData, 0, &info.data);
    g_prop->propGetIntN(h, kOfxImagePropBounds, 4, &info.bounds.x1);
    g_prop->propGetInt(h, kOfxImagePropRowBytes, 0, &info.row_bytes);
    g_prop->propGetString(h, kOfxImageEffectPropPixelDepth, 0, &info.depth);
    g_prop->propGetString(h, kOfxImageEffectPropComponents, 0, &info.components);
    info.ok = info.data && rows_hold_the_width(info) && info.row_bytes % 16 == 0 && info.depth &&
              !strcmp(info.depth, kOfxBitDepthFloat) && info.components &&
              !strcmp(info.components, kOfxImageComponentRGBA);
    return info;
}

std::string image_text(const ImageInfo& image) {
    const OfxRectI& b = image.bounds;
    char buf[256];
    snprintf(buf, sizeof buf, "%s, %s, bounds %d,%d..%d,%d, %d bytes per row%s%s",
             image.depth ? image.depth : "no depth", image.components ? image.components : "no components", b.x1, b.y1,
             b.x2, b.y2, image.row_bytes, image.data ? "" : ", no data", image.ok ? "" : " (REFUSED)");
    return buf;
}

// Hosts do not tell the user why a render failed: once per session, the log says what was handed over.
void log_refused_images(const ImageInfo& src, const ImageInfo& dst) {
    static std::atomic<bool> logged{false};
    if (!logged.exchange(true))
        log_line("cannot use the images from the host: source %s; output %s", image_text(src).c_str(),
                 image_text(dst).c_str());
}

// The file's name without its folders: the log is meant to be sent to others.
std::string file_name(const std::string& path) {
    const size_t slash = path.find_last_of("/\\");
    return slash == std::string::npos ? path : path.substr(slash + 1);
}

// Whether this picture follows the last one of the instance, as during playback and in a render job.
// A slow render is recognized by the time of the pictures.
bool is_running(const Instance* inst, double time, Clock::time_point now) {
    const double step = std::abs(time - inst->rendered_time);
    return now - inst->rendered_at < std::chrono::seconds(2) || (step > 0.0 && step <= 3.0);
}

// Whether playback goes on after a stop. In a slow render the picture before took long too.
bool is_resumed(const Instance* inst, Clock::time_point now) {
    const auto gap = now - inst->rendered_at;
    return gap >= std::chrono::seconds(2) && gap / 4 > inst->pace;
}

// Remembers a picture for these two. `started` is when it was asked for: reading a file can take
// longer than a pause. `use` may be null.
void note_picture(Instance* inst, double time, const StabilisUse* use, Clock::time_point started) {
    const double step = std::abs(time - inst->rendered_time);
    const auto gap = started - inst->rendered_at;
    if (step > 0.0 && step <= 3.0) {
        inst->pace = gap;
    } else if (step > 0.0 || gap >= std::chrono::seconds(2)) {
        // A click into the clip or a trim: playback can start here at any time. At the start of the
        // clip it can also be a slow render, for which Resolve often asks for the first frame twice.
        // With 5 s, only a gap of more than 20 s counts as a stop there
        const bool at_start = use && time < use->first + 2.0;
        inst->pace = at_start ? Clock::duration(std::chrono::seconds(5)) : Clock::duration::zero();
    }
    inst->rendered_at = Clock::now();
    inst->rendered_time = time;
}

// Opens (or reuses) the engine's clip for the current source and parameters. `use` is the part of
// the clip that is on the timeline (null if the host does not say). It and the ranges file
// count only if no range is set.
const StabilisClip* clip_for(Instance* inst, const std::string& path, const StabilisParams& params,
                             const StabilisUse* use, double time) {
    const auto now = Clock::now();
    // The crop must not change during playback or in the middle of a render: what has turned out to
    // be wrong or out of date is corrected at the next pause
    const bool running = inst->clip && is_running(inst, time, now);
    constexpr long long kNoRangesFile = -1;
    const bool automatic = params.first_frame < 0 && params.last_frame < 0;
    long long stamp = automatic ? stabilis_ranges_stamp() : kNoRangesFile;
    if (automatic && running && !is_resumed(inst, now) && inst->ranges_stamp != kNoRangesFile)
        stamp = inst->ranges_stamp;
    if (!automatic) use = nullptr;
    // Another file may appear at the same path (the next card's C0001.MP4)
    const platform::FileStamp file = platform::file_stamp(path);
    char text[256];
    snprintf(text, sizeof text, "|%lld|%lld|%.6f|%.6f|%.6f|%.0f|%.0f|%d|%d|%.6f|%lld|", file.size,
             file.modified_ns, params.smoothing_s, params.max_zoom, params.fps, params.video_width,
             params.video_height, params.first_frame, params.last_frame, params.focal_length_mm, stamp);
    const std::string settings = path + text;
    std::string key = settings;
    if (use) {
        snprintf(text, sizeof text, "%.17g|%.17g|%.17g|%.17g", use->first, use->last, use->start, use->end);
        key += text;
    }
    if (inst->clip && inst->key == key) {
        if (use && !stabilis_covers(inst->clip, use)) inst->outdated = true;
        if (running || !inst->outdated) return inst->clip;
    } else if (!inst->clip && inst->last_error_code != STABILIS_OK && inst->key.compare(0, settings.size(), settings) == 0) {
        // A refused file is not read again for every frame or trim, one that could not be read
        // (drive not connected yet) after a few seconds
        if (inst->last_error_code != STABILIS_ERROR_FILE || now - inst->failed_at <= std::chrono::seconds(3))
            return nullptr;
    }
    // The engine returns the same handle while nothing it depends on changed
    // (e.g. the ranges file was rewritten for other files): log only real changes
    const StabilisClip* previous = inst->clip;
    inst->clip = stabilis_open(path.c_str(), &params, use);
    inst->key = key;
    inst->ranges_stamp = stamp;
    inst->outdated = false;
    const bool same = inst->clip && inst->clip == previous;
    if (previous) stabilis_close(previous);
    const int error = inst->clip ? STABILIS_OK : stabilis_last_error_code();
    if (!inst->clip) {
        const char* err = stabilis_last_error();
        inst->last_error = err ? err : "";
        inst->last_error_code = error;
        inst->failed_at = now;
    } else if (!same) {
        inst->last_error.clear();
        inst->last_error_code = STABILIS_OK;
        const int frames = stabilis_frame_count(inst->clip), used = stabilis_analysis_frames(inst->clip);
        std::string info = stabilis_describe(inst->clip);
        std::replace(info.begin(), info.end(), '\n', '|');
        log_line("opened %s: %d frames, zoom %.4f (smoothing %.2f s, %.0fx%.0f @ %.3f fps, host %.3f fps, zoom for %d "
                 "frames, lens focal length %.1f mm if not recorded) [%s]",
                 file_name(path).c_str(), frames, stabilis_zoom(inst->clip), params.smoothing_s, params.video_width,
                 params.video_height, stabilis_fps(inst->clip), params.fps, used, params.focal_length_mm,
                 info.c_str());
    }
    const char* focal_length = stabilis_recorded_focal_length(path.c_str());
    const bool recorded = focal_length && *focal_length;
    std::lock_guard<std::mutex> lock(inst->focal_length_mutex);
    inst->focal_length_recorded = recorded;
    inst->focal_length_text = recorded                        ? focal_length
                              : error == STABILIS_ERROR_FILE ? kNotReadYet
                                                             : "not recorded";
    return inst->clip;
}

// Why the engine refused the clip, as shown on the picture.
std::string refusal_text(const Instance* inst, bool has_src_frame) {
    if (inst->last_error_code != STABILIS_ERROR_SHAPE)
        return inst->last_error.empty() ? "Unknown error." : inst->last_error;
    return has_src_frame ? "The timeline has a different shape than this clip. Use a timeline with the aspect ratio of "
                           "the clip. Or remove the effect, select the clip on the Edit page and run Workspace > Scripts > "
                           "Stabilis - Stabilize Selected (Resolve Studio)."
                         : "The picture does not have the shape of the camera file. Connect Stabilis directly to "
                           "MediaIn.";
}

// The strip for this text on an output image of this size. A strip takes 11 to 19 MB on UHD, so
// the plugin keeps only the last few and not one for every clip that has ever shown one.
std::shared_ptr<const stabilis::Banner> banner_for(stabilis::BannerStyle style, const std::string& message, int width,
                                                   int height) {
    // Never destroyed: a host may end the process while one of its threads still renders
    static std::mutex& mutex = *new std::mutex;
    static auto& recent = *new std::deque<std::pair<std::string, std::shared_ptr<const stabilis::Banner>>>;
    char size[64];
    snprintf(size, sizeof size, "|%d|%d|%d", (int)style, width, height);
    const std::string key = message + size;
    std::lock_guard<std::mutex> lock(mutex);
    for (const auto& [k, banner] : recent)
        if (k == key) return banner;
    const bool warning = style == stabilis::BannerStyle::warning;
    const std::string title =
        warning ? "Stabilis: this clip is not stabilized" : std::string("Stabilis ") + stabilis_version();
    auto banner = std::make_shared<const stabilis::Banner>(
        stabilis::make_banner(style, width, height, title, message));
    recent.emplace_front(key, banner);
    if (recent.size() > 4) recent.pop_back();
    return banner;
}

// Part of the output that the source covers, in the images' common coordinates.
struct Overlap {
    int x1, y1, x2, y2;
    bool empty() const { return x1 >= x2 || y1 >= y2; }
};

Overlap overlap_of(const ImageInfo& src, const ImageInfo& dst) {
    return {std::max(src.bounds.x1, dst.bounds.x1), std::max(src.bounds.y1, dst.bounds.y1),
            std::min(src.bounds.x2, dst.bounds.x2), std::min(src.bounds.y2, dst.bounds.y2)};
}

ptrdiff_t offset_in(const ImageInfo& image, int x, int y) {
    return (ptrdiff_t)(y - image.bounds.y1) * image.row_bytes + (ptrdiff_t)(x - image.bounds.x1) * 16;
}

// Pass-through: copies the part of the source that overlaps the output and
// clears the rest, so a source with other bounds is never read past its end.
void copy_cpu(const ImageInfo& src, const ImageInfo& dst) {
    const Overlap o = overlap_of(src, dst);
    const size_t dst_width = (size_t)(dst.bounds.x2 - dst.bounds.x1) * 16;
    for (int y = dst.bounds.y1; y < dst.bounds.y2; ++y) {
        char* row = static_cast<char*>(dst.data) + offset_in(dst, dst.bounds.x1, y);
        if (o.empty() || y < o.y1 || y >= o.y2) {
            memset(row, 0, dst_width);
            continue;
        }
        const size_t before = (size_t)(o.x1 - dst.bounds.x1) * 16, covered = (size_t)(o.x2 - o.x1) * 16;
        memset(row, 0, before);
        memcpy(row + before, static_cast<const char*>(src.data) + offset_in(src, o.x1, y), covered);
        memset(row + before + covered, 0, dst_width - before - covered);
    }
}

#if defined(__APPLE__)
bool copy_metal(void* queue, const ImageInfo& src, const ImageInfo& dst) {
    const Overlap o = overlap_of(src, dst);
    const size_t size = (size_t)(dst.bounds.y2 - dst.bounds.y1) * dst.row_bytes;
    if (o.empty()) return stabilis_metal_copy(queue, src.data, dst.data, size, 0, 0, 0, 0, 0, 0);
    return stabilis_metal_copy(queue, src.data, dst.data, size, offset_in(src, o.x1, o.y1),
                               offset_in(dst, o.x1, o.y1), src.row_bytes, dst.row_bytes, (size_t)(o.x2 - o.x1) * 16,
                               o.y2 - o.y1);
}
#endif

OfxStatus render(OfxImageEffectHandle effect, OfxPropertySetHandle in_args) {
    double time = 0.0;
    g_prop->propGetDouble(in_args, kOfxPropTime, 0, &time);
#if defined(__APPLE__)
    int metal = 0;
    g_prop->propGetInt(in_args, kOfxImageEffectPropMetalEnabled, 0, &metal);
    void* queue = nullptr;
    g_prop->propGetPointer(in_args, kOfxImageEffectPropMetalCommandQueue, 0, &queue);
#endif
    double scale[2] = {1.0, 1.0};
    g_prop->propGetDoubleN(in_args, kOfxImageEffectPropRenderScale, 2, scale);
    int src_frame = 0;
    const bool has_src_frame = g_prop->propGetInt(in_args, kResolvePropSrcFrame, 0, &src_frame) == kOfxStatOK;

    if (!(scale[0] > 0.0 && scale[1] > 0.0)) scale[0] = scale[1] = 1.0;

    OfxImageClipHandle src_clip = nullptr, dst_clip = nullptr;
    if (g_effect->clipGetHandle(effect, kOfxImageEffectSimpleSourceClipName, &src_clip, nullptr) != kOfxStatOK ||
        g_effect->clipGetHandle(effect, kOfxImageEffectOutputClipName, &dst_clip, nullptr) != kOfxStatOK)
        return kOfxStatFailed;
    OfxPropertySetHandle src_h = nullptr, dst_h = nullptr;
    g_effect->clipGetImage(src_clip, time, nullptr, &src_h);
    g_effect->clipGetImage(dst_clip, time, nullptr, &dst_h);
    struct Release {
        OfxPropertySetHandle a, b;
        ~Release() {
            if (a) g_effect->clipReleaseImage(a);
            if (b) g_effect->clipReleaseImage(b);
        }
    } release{src_h, dst_h};

    const ImageInfo src = image_info(src_h), dst = image_info(dst_h);
    if (!src.data || !dst.data) {
        if (src_h && dst_h) log_refused_images(src, dst);
        return kOfxStatFailed;
    }
    const int width = dst.bounds.x2 - dst.bounds.x1, height = dst.bounds.y2 - dst.bounds.y1;
    const bool same_geometry = src.bounds.x1 == dst.bounds.x1 && src.bounds.y1 == dst.bounds.y1 &&
                               src.bounds.x2 == dst.bounds.x2 && src.bounds.y2 == dst.bounds.y2;

    // Source file and engine clip
    OfxPropertySetHandle props = nullptr;
    std::string path;
    int n = 0;
    if (g_effect->getPropertySet(effect, &props) == kOfxStatOK && props &&
        g_prop->propGetDimension(props, kResolvePropSrcFilePath, &n) == kOfxStatOK) {
        for (int i = 0; i < std::max(n, 1) && path.empty(); ++i) {
            char* s = nullptr;
            if (g_prop->propGetString(props, kResolvePropSrcFilePath, i, &s) == kOfxStatOK && s) path = s;
        }
    }

    Instance* inst = instance_of(effect);
    StabilisUse use{};
    const bool told = used_part(effect, time, has_src_frame ? std::max(src_frame, 0) : -1, &use);
    if (inst) log_ranges(inst, effect, time, told ? &use : nullptr);
    const int frame_offset = param_int(effect, "frame_offset", time, 0);
    const int frame =
        (has_src_frame ? src_frame : (int)std::lround(time - source_range_start(effect))) + frame_offset;
    const bool show_info = param_bool(effect, "show_info", time);
    const StabilisClip* clip = nullptr;
    StabilisParams params{};
    std::string refused;  // why this clip is not stabilized (shown on the picture)
    bool asked = false;   // the engine was asked about the file
    if (inst && !path.empty() && same_geometry && width > 0 && height > 0) {
        std::lock_guard<std::mutex> lock(inst->mutex);
        params.smoothing_s = param_double(effect, "smoothing", time, 0.5);
        params.max_zoom = param_double(effect, "max_zoom", time, 1.3);
        params.focal_length_mm = param_double(effect, kFocalLength, time, 0.0);
        params.fps = clip_frame_rate(effect);
        params.video_width = std::round(width / scale[0]);
        params.video_height = std::round(height / scale[1]);
        params.first_frame = param_int(effect, "range_start", time, -1);
        params.last_frame = param_int(effect, "range_end", time, -1);
        // The crop is chosen with half a second to spare. With a larger offset the motion data comes
        // from other frames than the used ones
        const bool automatic = params.first_frame < 0 && params.last_frame < 0;
        if (param_bool(effect, "whole_file", time) || (automatic && std::abs(frame_offset) > 12)) {
            params.first_frame = 0;
            params.last_frame = -1;
        }
        const auto started = Clock::now();
        clip = clip_for(inst, path, params, told ? &use : nullptr, time);
        note_picture(inst, time, told ? &use : nullptr, started);
        if (!clip) {
            refused = refusal_text(inst, has_src_frame);
        } else if (has_src_frame && !is_file_frame(effect, src_frame, clip)) {
            clip = nullptr;
            refused = "Put Stabilis on the camera clip itself. On a freeze frame, an adjustment clip or the whole "
                      "timeline, DaVinci Resolve does not say which frame of the file is shown.";
        }
        asked = true;
    } else if (!path.empty()) {
        refused = "DaVinci Resolve asked for a picture of another size than the one it handed over.";
    } else {
        static std::atomic<bool> logged{false};  // effect previews in Resolve get no file: once per session is enough
        if (!logged.exchange(true))
            log_line("no source file path from the host (time %.2f, %s)", time,
                     has_src_frame ? ("SrcFrame " + std::to_string(src_frame)).c_str() : "no SrcFrame");
        if (show_info)
            refused = "DaVinci Resolve does not say which file this is. Put Stabilis on the camera clip itself.";
    }

    if (asked) show_focal_length(effect, inst);

    std::vector<float> map;
    WarpParams wp{};
    if (clip) {
        log_render(inst, time, has_src_frame, src_frame, frame, dst.bounds, scale, params);
        int cols = 0, rows = 0;
        stabilis_grid(clip, kGridStep, &cols, &rows);
        map.resize((size_t)2 * cols * rows);
        if (stabilis_map(clip, frame, kGridStep, map.data(), map.size()) != STABILIS_OK) {
            refused = stabilis_last_error();
            map.clear();
        }
        wp = WarpParams{width, height, src.row_bytes / 16, dst.row_bytes / 16, cols, rows, (float)kGridStep, 1.0f,
                        (float)scale[0], (float)scale[1], (float)params.video_height};
    }

#if defined(__APPLE__)
    bool warped = false;
    if (metal && !map.empty()) {
        const char* err = nullptr;
        warped = stabilis_metal_warp(queue, src.data, dst.data, map.data(), map.size(), &wp, &err);
        if (!warped) refused = std::string("The graphics processor could not do the work (") + (err ? err : "?") + ").";
    }
#endif
    if (inst && !refused.empty()) {
        std::lock_guard<std::mutex> lock(inst->mutex);
        if (inst->refusal != refused) log_line("not stabilized: %s: %s", file_name(path).c_str(), refused.c_str());
        inst->refusal = refused;
    } else if (inst && clip) {
        std::lock_guard<std::mutex> lock(inst->mutex);
        inst->refusal.clear();
    }

    std::shared_ptr<const stabilis::Banner> banner;
    if (inst && rows_hold_the_width(dst) && (!refused.empty() || (clip && show_info))) {
        const auto style = refused.empty() ? stabilis::BannerStyle::info : stabilis::BannerStyle::warning;
        banner = banner_for(style, refused.empty() ? stabilis_describe(clip) : refused, width, height);
        if (banner->height < 1) banner.reset();
    }
    // The top rows of the picture: rows go up. The unused end of a row belongs to the host
    const ptrdiff_t banner_offset = banner ? offset_in(dst, dst.bounds.x1, dst.bounds.y2 - banner->height) : 0;
    const size_t banner_row = (size_t)width * 16;

#if defined(__APPLE__)
    if (metal) {
        if (!warped && !copy_metal(queue, src, dst)) return kOfxStatFailed;
        if (banner && !stabilis_metal_overlay(queue, dst.data, banner_offset, dst.row_bytes, banner->pixels.data(),
                                              banner_row, banner->height))
            log_line("Metal banner failed");
        return kOfxStatOK;
    }
#endif

    if (!src.ok || !dst.ok) {
        log_refused_images(src, dst);
        return kOfxStatErrUnsupported;
    }
    if (map.empty()) {
        copy_cpu(src, dst);
    } else {
        // The host does not split frames for us (HostFrameThreading 0): the rows go to all cores
        stabilis::warp_cpu(static_cast<const float*>(src.data), static_cast<float*>(dst.data), wp, map.data());
    }
    for (int j = 0; banner && j < banner->height; ++j)
        memcpy(static_cast<char*>(dst.data) + banner_offset + (ptrdiff_t)j * dst.row_bytes,
               &banner->pixels[(size_t)j * width * 4], banner_row);
    return kOfxStatOK;
}

// What a problem report needs first: versions of the plugin, the host and the system.
void log_session() {
    char* host = nullptr;
    char* host_version = nullptr;
    if (g_host->host) {
        g_prop->propGetString(g_host->host, kOfxPropName, 0, &host);
        g_prop->propGetString(g_host->host, kOfxPropVersionLabel, 0, &host_version);
    }
    log_line("---- Stabilis %s (%s), host %s %s, %s ----", stabilis_version(), STABILIS_COMMIT, host ? host : "?",
             host_version ? host_version : "", platform::system_name().c_str());
}

OfxStatus dispatch_action(const char* action, const void* handle, OfxPropertySetHandle in_args) {
    auto effect = static_cast<OfxImageEffectHandle>(const_cast<void*>(handle));
    if (!strcmp(action, kOfxActionLoad)) {
        if (!g_host) return kOfxStatErrMissingHostFeature;
        g_prop = static_cast<const OfxPropertySuiteV1*>(g_host->fetchSuite(g_host->host, kOfxPropertySuite, 1));
        g_effect = static_cast<const OfxImageEffectSuiteV1*>(g_host->fetchSuite(g_host->host, kOfxImageEffectSuite, 1));
        g_param = static_cast<const OfxParameterSuiteV1*>(g_host->fetchSuite(g_host->host, kOfxParameterSuite, 1));
        g_timeline = static_cast<const OfxTimeLineSuiteV1*>(g_host->fetchSuite(g_host->host, kOfxTimeLineSuite, 1));
        if (!g_prop || !g_effect || !g_param) return kOfxStatErrMissingHostFeature;
        platform::stay_loaded();
        log_session();
        return kOfxStatOK;
    }
    if (!g_prop || !g_effect || !g_param) return kOfxStatErrMissingHostFeature;
    if (!strcmp(action, kOfxActionDescribe)) return describe(effect);
    if (!strcmp(action, kOfxImageEffectActionDescribeInContext)) return describe_in_context(effect);
    if (!strcmp(action, kOfxActionCreateInstance)) {
        OfxPropertySetHandle props = nullptr;
        if (g_effect->getPropertySet(effect, &props) != kOfxStatOK || !props) return kOfxStatFailed;
        Instance* inst = new Instance;
        g_prop->propSetPointer(props, kOfxPropInstanceData, 0, inst);
        show_focal_length(effect, inst);
        return kOfxStatOK;
    }
    if (!strcmp(action, kOfxActionInstanceChanged)) {
        // The user reset the row that shows the recorded focal length: put it back
        char* name = nullptr;
        char* reason = nullptr;
        if (in_args) {
            g_prop->propGetString(in_args, kOfxPropName, 0, &name);
            g_prop->propGetString(in_args, kOfxPropChangeReason, 0, &reason);
        }
        Instance* inst = instance_of(effect);
        if (!inst || !name || strcmp(name, kRecordedFocalLength) || !reason || strcmp(reason, kOfxChangeUserEdited))
            return kOfxStatReplyDefault;
        show_focal_length(effect, inst);
        return kOfxStatOK;
    }
    if (!strcmp(action, kOfxActionDestroyInstance)) {
        Instance* inst = instance_of(effect);
        if (inst && inst->clip) stabilis_close(inst->clip);
        delete inst;
        return kOfxStatOK;
    }
    if (!strcmp(action, kOfxImageEffectActionRender)) return render(effect, in_args);
    return kOfxStatReplyDefault;
}

// The host calls this through C: no exception may leave it.
OfxStatus main_entry(const char* action, const void* handle, OfxPropertySetHandle in_args, OfxPropertySetHandle) {
    try {
        return dispatch_action(action, handle, in_args);
    } catch (const std::bad_alloc&) {
        return kOfxStatErrMemory;
    } catch (...) {
        return kOfxStatFailed;
    }
}

void set_host(OfxHost* host) { g_host = host; }

OfxPlugin g_plugin = {kOfxImageEffectPluginApi, 1, kPluginId, 0, 0, set_host, main_entry};

// Hosts find the effect of a saved project by its identifier and major version,
// so the major number stays 0 for good and only the minor one grows with releases.
OfxPlugin* plugin() {
    unsigned major = 0, minor = 0;
    sscanf(stabilis_version(), "%u.%u", &major, &minor);
    g_plugin.pluginVersionMinor = 100 * major + minor;
    return &g_plugin;
}

}  // namespace

void stabilis::log_message(const char* text) { log_line("%s", text); }

OfxPlugin* stabilis_main_plugin() { return plugin(); }

#ifndef STABILIS_DEV_BUNDLE
STABILIS_EXPORT int OfxGetNumberOfPlugins(void) { return 1; }
STABILIS_EXPORT OfxPlugin* OfxGetPlugin(int nth) { return nth == 0 ? plugin() : nullptr; }
#endif
