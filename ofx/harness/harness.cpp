// SPDX-License-Identifier: GPL-3.0-or-later
// Out-of-host test for the Stabilis OFX plugin: a minimal OpenFX host that
// loads the plugin, renders one frame through the CPU path and, on macOS,
// through a real Metal queue, and checks the geometry against the engine's
// exact map. build.sh builds it with both paths for macOS, ofx/CMakeLists.txt
// with the CPU path alone for Windows and Linux.
//
// The input is a "coordinate image" (R = column, G = row, rows going up), so
// every output pixel holds the source position the plugin sampled. That is
// compared with the position the engine computes for the same output pixel
// centre (stabilis_map with a 1 px step), which checks the map interpolation,
// the row flip and the render scale handling end to end. It renders at full
// size, at half size, at a size scaled unequally in the two directions (as
// Resolve's thumbnails are), with padded rows and with the top row first in
// memory (CPU path only: OpenFX allows it for no other).
// Then the strips at the top of the picture: the clip info, and the red one for
// a frame that is not in the file, a vertical timeline and a missing file, and
// what the Inspector shows as the recorded focal length on the way. Then clips
// of which only a part is on the timeline, reported as Resolve does it, and the
// same clip under a path with spaces and letters outside ASCII.
// Before all this it opens the plugin, asks what is in it and closes it again, as
// the helper program of Resolve on Linux does. At the end it unloads the plugin.
// The engine's worker threads never end, so the code has to stay in memory.
// For a clip the engine refuses (e.g. no gyro data) it checks only the red
// strip and that path. With HARNESS_MUST_STABILIZE=1 such a clip is a failure.
// HARNESS_BANNER=DIR saves every strip there as NAME.ppm.
//
//   harness BUNDLE_BINARY CLIP FRAME [FOCAL_MM]

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <map>
#include <string>
#include <system_error>
#include <thread>
#include <vector>

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#else
#include <dlfcn.h>
#include <unistd.h>
#endif

#include "ofxCore.h"
#include "ofxGPURender.h"
#include "ofxImageEffect.h"
#include "ofxTimeLine.h"
#include "platform.h"
#include "resolve_ext.h"
#include "stabilis.h"

#if defined(HARNESS_METAL)
#include "harness_metal.h"
#endif

namespace {

namespace fs = std::filesystem;

// What differs between the systems. Texts are UTF-8, also those of paths.

#if defined(_WIN32)

using Library = HMODULE;

Library open_library(const fs::path& path) {
    const Library lib = LoadLibraryW(path.c_str());
    if (!lib) fprintf(stderr, "LoadLibrary: error %lu\n", GetLastError());
    return lib;
}

template <class Function>
Function* entry_point(Library lib, const char* name) {
    return reinterpret_cast<Function*>(reinterpret_cast<void*>(GetProcAddress(lib, name)));
}

bool close_library(Library lib) { return FreeLibrary(lib) != 0; }

bool in_memory(const fs::path& path) { return GetModuleHandleW(path.filename().c_str()) != nullptr; }

void set_home(const fs::path& folder) { SetEnvironmentVariableW(L"LOCALAPPDATA", folder.c_str()); }

unsigned long process_id() { return GetCurrentProcessId(); }

#else

using Library = void*;

Library open_library(const fs::path& path) {
    const Library lib = dlopen(path.c_str(), RTLD_NOW | RTLD_LOCAL);
    if (!lib) fprintf(stderr, "dlopen: %s\n", dlerror());
    return lib;
}

template <class Function>
Function* entry_point(Library lib, const char* name) {
    return reinterpret_cast<Function*>(dlsym(lib, name));
}

bool close_library(Library lib) { return dlclose(lib) == 0; }

bool in_memory(const fs::path& path) { return dlopen(path.c_str(), RTLD_NOW | RTLD_NOLOAD) != nullptr; }

void set_home(const fs::path& folder) { setenv("HOME", folder.c_str(), 1); }

int process_id() { return getpid(); }

#endif

// Makes the clip available at another path: as a symbolic link, on Windows, where not every user
// may create one, as a hard link or, if the clip is on another drive, as a copy.
bool place_clip(const fs::path& clip, const fs::path& at) {
    std::error_code error;
#if defined(_WIN32)
    fs::create_hard_link(clip, at, error);
    if (error) fs::copy_file(clip, at, error);
#else
    fs::create_symlink(clip, at, error);
#endif
    if (error) printf("  cannot place the clip there: %s\n", error.message().c_str());
    return !error;
}

struct Prop {
    std::vector<std::string> s;
    std::vector<int> i;
    std::vector<double> d;
    std::vector<void*> p;
};

struct PropSet {
    std::map<std::string, Prop> props;
};

PropSet* ps(OfxPropertySetHandle h) { return reinterpret_cast<PropSet*>(h); }

template <class T>
OfxStatus set_value(std::vector<T>& v, int index, const T& value) {
    if (index < 0) return kOfxStatErrBadIndex;
    if ((size_t)index >= v.size()) v.resize(index + 1);
    v[index] = value;
    return kOfxStatOK;
}

template <class T>
OfxStatus get_value(const PropSet* set, const char* name, std::vector<T> Prop::*member, int index, T* out) {
    auto it = set->props.find(name);
    if (it == set->props.end()) return kOfxStatErrUnknown;
    const auto& v = it->second.*member;
    if (index < 0 || (size_t)index >= v.size()) return kOfxStatErrBadIndex;
    *out = v[index];
    return kOfxStatOK;
}

OfxStatus propSetPointer(OfxPropertySetHandle h, const char* n, int i, void* v) { return set_value(ps(h)->props[n].p, i, v); }
OfxStatus propSetString(OfxPropertySetHandle h, const char* n, int i, const char* v) { return set_value(ps(h)->props[n].s, i, std::string(v ? v : "")); }
OfxStatus propSetDouble(OfxPropertySetHandle h, const char* n, int i, double v) { return set_value(ps(h)->props[n].d, i, v); }
OfxStatus propSetInt(OfxPropertySetHandle h, const char* n, int i, int v) { return set_value(ps(h)->props[n].i, i, v); }
OfxStatus propSetPointerN(OfxPropertySetHandle h, const char* n, int c, void* const* v) { for (int i = 0; i < c; ++i) propSetPointer(h, n, i, v[i]); return kOfxStatOK; }
OfxStatus propSetStringN(OfxPropertySetHandle h, const char* n, int c, const char* const* v) { for (int i = 0; i < c; ++i) propSetString(h, n, i, v[i]); return kOfxStatOK; }
OfxStatus propSetDoubleN(OfxPropertySetHandle h, const char* n, int c, const double* v) { for (int i = 0; i < c; ++i) propSetDouble(h, n, i, v[i]); return kOfxStatOK; }
OfxStatus propSetIntN(OfxPropertySetHandle h, const char* n, int c, const int* v) { for (int i = 0; i < c; ++i) propSetInt(h, n, i, v[i]); return kOfxStatOK; }
OfxStatus propGetPointer(OfxPropertySetHandle h, const char* n, int i, void** v) { return get_value(ps(h), n, &Prop::p, i, v); }
OfxStatus propGetString(OfxPropertySetHandle h, const char* n, int i, char** v) {
    auto it = ps(h)->props.find(n);
    if (it == ps(h)->props.end()) return kOfxStatErrUnknown;
    if (i < 0 || (size_t)i >= it->second.s.size()) return kOfxStatErrBadIndex;
    *v = const_cast<char*>(it->second.s[i].c_str());
    return kOfxStatOK;
}
OfxStatus propGetDouble(OfxPropertySetHandle h, const char* n, int i, double* v) { return get_value(ps(h), n, &Prop::d, i, v); }
OfxStatus propGetInt(OfxPropertySetHandle h, const char* n, int i, int* v) { return get_value(ps(h), n, &Prop::i, i, v); }
OfxStatus propGetPointerN(OfxPropertySetHandle h, const char* n, int c, void** v) { for (int i = 0; i < c; ++i) if (propGetPointer(h, n, i, v + i)) return kOfxStatErrUnknown; return kOfxStatOK; }
OfxStatus propGetStringN(OfxPropertySetHandle h, const char* n, int c, char** v) { for (int i = 0; i < c; ++i) if (propGetString(h, n, i, v + i)) return kOfxStatErrUnknown; return kOfxStatOK; }
OfxStatus propGetDoubleN(OfxPropertySetHandle h, const char* n, int c, double* v) { for (int i = 0; i < c; ++i) if (propGetDouble(h, n, i, v + i)) return kOfxStatErrUnknown; return kOfxStatOK; }
OfxStatus propGetIntN(OfxPropertySetHandle h, const char* n, int c, int* v) { for (int i = 0; i < c; ++i) if (propGetInt(h, n, i, v + i)) return kOfxStatErrUnknown; return kOfxStatOK; }
OfxStatus propReset(OfxPropertySetHandle h, const char* n) { ps(h)->props.erase(n); return kOfxStatOK; }
OfxStatus propGetDimension(OfxPropertySetHandle h, const char* n, int* count) {
    auto it = ps(h)->props.find(n);
    if (it == ps(h)->props.end()) return kOfxStatErrUnknown;
    const Prop& p = it->second;
    *count = (int)std::max({p.s.size(), p.i.size(), p.d.size(), p.p.size()});
    return kOfxStatOK;
}

struct Param {
    std::string type, name;
    PropSet props;
};

struct ParamSet {
    std::map<std::string, Param> params;
};

struct Clip {
    PropSet props;
    PropSet image;
};

struct Effect {
    PropSet props;
    ParamSet params;
    std::map<std::string, Clip> clips;
};

Effect* fx(OfxImageEffectHandle h) { return reinterpret_cast<Effect*>(h); }

OfxStatus getPropertySet(OfxImageEffectHandle e, OfxPropertySetHandle* out) { *out = reinterpret_cast<OfxPropertySetHandle>(&fx(e)->props); return kOfxStatOK; }
OfxStatus getParamSet(OfxImageEffectHandle e, OfxParamSetHandle* out) { *out = reinterpret_cast<OfxParamSetHandle>(&fx(e)->params); return kOfxStatOK; }
OfxStatus clipDefine(OfxImageEffectHandle e, const char* name, OfxPropertySetHandle* props) {
    *props = reinterpret_cast<OfxPropertySetHandle>(&fx(e)->clips[name].props);
    return kOfxStatOK;
}
OfxStatus clipGetHandle(OfxImageEffectHandle e, const char* name, OfxImageClipHandle* clip, OfxPropertySetHandle* props) {
    auto it = fx(e)->clips.find(name);
    if (it == fx(e)->clips.end()) return kOfxStatErrUnknown;
    *clip = reinterpret_cast<OfxImageClipHandle>(&it->second);
    if (props) *props = reinterpret_cast<OfxPropertySetHandle>(&it->second.props);
    return kOfxStatOK;
}
OfxStatus clipGetPropertySet(OfxImageClipHandle c, OfxPropertySetHandle* props) { *props = reinterpret_cast<OfxPropertySetHandle>(&reinterpret_cast<Clip*>(c)->props); return kOfxStatOK; }
OfxStatus clipGetImage(OfxImageClipHandle c, OfxTime, const OfxRectD*, OfxPropertySetHandle* image) { *image = reinterpret_cast<OfxPropertySetHandle>(&reinterpret_cast<Clip*>(c)->image); return kOfxStatOK; }
OfxStatus clipReleaseImage(OfxPropertySetHandle) { return kOfxStatOK; }
OfxStatus clipGetRegionOfDefinition(OfxImageClipHandle, OfxTime, OfxRectD*) { return kOfxStatErrUnsupported; }
int abortFn(OfxImageEffectHandle) { return 0; }

OfxStatus paramDefine(OfxParamSetHandle s, const char* type, const char* name, OfxPropertySetHandle* props) {
    Param& p = reinterpret_cast<ParamSet*>(s)->params[name];
    p.type = type;
    p.name = name;
    if (props) *props = reinterpret_cast<OfxPropertySetHandle>(&p.props);
    return kOfxStatOK;
}
OfxStatus paramGetHandle(OfxParamSetHandle s, const char* name, OfxParamHandle* param, OfxPropertySetHandle* props) {
    auto& params = reinterpret_cast<ParamSet*>(s)->params;
    auto it = params.find(name);
    if (it == params.end()) return kOfxStatErrUnknown;
    *param = reinterpret_cast<OfxParamHandle>(&it->second);
    if (props) *props = reinterpret_cast<OfxPropertySetHandle>(&it->second.props);
    return kOfxStatOK;
}
OfxStatus paramValue(OfxParamHandle h, va_list args) {
    Param* p = reinterpret_cast<Param*>(h);
    const OfxPropertySetHandle props = reinterpret_cast<OfxPropertySetHandle>(&p->props);
    if (p->type == kOfxParamTypeDouble) {
        double* out = va_arg(args, double*);
        return propGetDouble(props, kOfxParamPropDefault, 0, out);
    }
    if (p->type == kOfxParamTypeInteger || p->type == kOfxParamTypeBoolean) {
        int* out = va_arg(args, int*);
        return propGetInt(props, kOfxParamPropDefault, 0, out);
    }
    if (p->type == kOfxParamTypeString) {
        char** out = va_arg(args, char**);
        return propGetString(props, kOfxParamPropDefault, 0, out);
    }
    return kOfxStatErrUnsupported;
}
OfxStatus paramGetValue(OfxParamHandle h, ...) { va_list a; va_start(a, h); OfxStatus s = paramValue(h, a); va_end(a); return s; }
// Like Resolve, tells the plugin about the change before it returns.
void (*g_param_changed)(const char* name) = nullptr;
OfxStatus paramSetValue(OfxParamHandle h, ...) {
    Param* p = reinterpret_cast<Param*>(h);
    if (p->type != kOfxParamTypeString) return kOfxStatErrUnsupported;
    va_list args;
    va_start(args, h);
    propSetString(reinterpret_cast<OfxPropertySetHandle>(&p->props), kOfxParamPropDefault, 0, va_arg(args, const char*));
    va_end(args);
    if (g_param_changed) g_param_changed(p->name.c_str());
    return kOfxStatOK;
}
OfxStatus paramGetValueAtTime(OfxParamHandle h, OfxTime time, ...) { va_list a; va_start(a, time); OfxStatus s = paramValue(h, a); va_end(a); return s; }

// The part of the clip that is on the timeline, in the time of the render calls. Null: not known.
const double* g_bounds = nullptr;
OfxStatus getTime(void*, double*) { return kOfxStatErrValue; }
OfxStatus gotoTime(void*, double) { return kOfxStatErrUnsupported; }
OfxStatus getTimeBounds(void*, double* first, double* last) {
    if (!g_bounds) return kOfxStatFailed;
    *first = g_bounds[0];
    *last = g_bounds[1];
    return kOfxStatOK;
}

OfxTimeLineSuiteV1 g_timeline_suite{getTime, gotoTime, getTimeBounds};
OfxPropertySuiteV1 g_prop_suite;
OfxImageEffectSuiteV1 g_effect_suite;
OfxParameterSuiteV1 g_param_suite;
PropSet g_host_props;

const void* fetchSuite(OfxPropertySetHandle, const char* name, int version) {
    if (version != 1) return nullptr;
    if (!strcmp(name, kOfxPropertySuite)) return &g_prop_suite;
    if (!strcmp(name, kOfxImageEffectSuite)) return &g_effect_suite;
    if (!strcmp(name, kOfxParameterSuite)) return &g_param_suite;
    if (!strcmp(name, kOfxTimeLineSuite)) return &g_timeline_suite;
    return nullptr;
}

void init_suites() {
    memset(&g_prop_suite, 0, sizeof g_prop_suite);
    g_prop_suite.propSetPointer = propSetPointer;
    g_prop_suite.propSetString = propSetString;
    g_prop_suite.propSetDouble = propSetDouble;
    g_prop_suite.propSetInt = propSetInt;
    g_prop_suite.propSetPointerN = propSetPointerN;
    g_prop_suite.propSetStringN = propSetStringN;
    g_prop_suite.propSetDoubleN = propSetDoubleN;
    g_prop_suite.propSetIntN = propSetIntN;
    g_prop_suite.propGetPointer = propGetPointer;
    g_prop_suite.propGetString = propGetString;
    g_prop_suite.propGetDouble = propGetDouble;
    g_prop_suite.propGetInt = propGetInt;
    g_prop_suite.propGetPointerN = propGetPointerN;
    g_prop_suite.propGetStringN = propGetStringN;
    g_prop_suite.propGetDoubleN = propGetDoubleN;
    g_prop_suite.propGetIntN = propGetIntN;
    g_prop_suite.propReset = propReset;
    g_prop_suite.propGetDimension = propGetDimension;
    memset(&g_effect_suite, 0, sizeof g_effect_suite);
    g_effect_suite.getPropertySet = getPropertySet;
    g_effect_suite.getParamSet = getParamSet;
    g_effect_suite.clipDefine = clipDefine;
    g_effect_suite.clipGetHandle = clipGetHandle;
    g_effect_suite.clipGetPropertySet = clipGetPropertySet;
    g_effect_suite.clipGetImage = clipGetImage;
    g_effect_suite.clipReleaseImage = clipReleaseImage;
    g_effect_suite.clipGetRegionOfDefinition = clipGetRegionOfDefinition;
    g_effect_suite.abort = abortFn;
    memset(&g_param_suite, 0, sizeof g_param_suite);
    g_param_suite.paramDefine = paramDefine;
    g_param_suite.paramGetHandle = paramGetHandle;
    g_param_suite.paramGetValue = paramGetValue;
    g_param_suite.paramGetValueAtTime = paramGetValueAtTime;
    g_param_suite.paramSetValue = paramSetValue;
}

// Size of the picture handed to the plugin, and how it lies in memory.
struct PictureSize {
    int w, h;
    double sx = 1.0, sy = 1.0;  // render scale
    int pad = 0;                // unused pixels at the end of every row
    bool top_first = false;     // the top row comes first in memory, so the row stride is negative
    int stride() const { return w + pad; }
    size_t floats() const { return (size_t)stride() * h * 4; }
    // Where the pixel is, in floats. Rows go up: y = 0 is the bottom row
    size_t at(int x, int y) const { return 4 * ((size_t)(top_first ? h - 1 - y : y) * stride() + x); }
};

// In the output before a render. No picture and no strip has such a value.
constexpr float kUnwritten = -3.0f;

void set_image(Clip& clip, void* data, const PictureSize& size) {
    PropSet& im = clip.image;
    OfxPropertySetHandle hd = reinterpret_cast<OfxPropertySetHandle>(&im);
    propSetPointer(hd, kOfxImagePropData, 0, data);  // the lower left pixel
    const int bounds[4] = {0, 0, size.w, size.h};
    propSetIntN(hd, kOfxImagePropBounds, 4, bounds);
    propSetIntN(hd, kOfxImagePropRegionOfDefinition, 4, bounds);
    propSetInt(hd, kOfxImagePropRowBytes, 0, size.stride() * (size.top_first ? -16 : 16));
    propSetString(hd, kOfxImageEffectPropPixelDepth, 0, kOfxBitDepthFloat);
    propSetString(hd, kOfxImageEffectPropComponents, 0, kOfxImageComponentRGBA);
}

struct Stats {
    double max = 0, sum = 0;
    size_t n = 0;
    void add(double e) { max = std::max(max, e); sum += e; ++n; }
    double mean() const { return n ? sum / (double)n : 0; }
};

// The plugin with one effect instance on one clip.
struct Host {
    OfxPlugin* plugin = nullptr;
    Effect effect;

    int call(const char* action, PropSet* in = nullptr, bool with_effect = true) {
        return plugin->mainEntry(action, with_effect ? &effect : nullptr, reinterpret_cast<OfxPropertySetHandle>(in),
                                 nullptr);
    }
    int changes = 0;  // values the plugin set by itself
    void changed(const char* name, const char* reason) {
        PropSet args;
        propSetString(reinterpret_cast<OfxPropertySetHandle>(&args), kOfxPropType, 0, kOfxTypeParameter);
        propSetString(reinterpret_cast<OfxPropertySetHandle>(&args), kOfxPropName, 0, name);
        propSetString(reinterpret_cast<OfxPropertySetHandle>(&args), kOfxPropChangeReason, 0, reason);
        call(kOfxActionInstanceChanged, &args);
    }
    // Parameters read back their defaults here: values go in as defaults
    void set(const char* name, double v) {
        propSetDouble(reinterpret_cast<OfxPropertySetHandle>(&effect.params.params.at(name).props),
                      kOfxParamPropDefault, 0, v);
    }
    void set(const char* name, const char* v) {
        propSetString(reinterpret_cast<OfxPropertySetHandle>(&effect.params.params.at(name).props),
                      kOfxParamPropDefault, 0, v);
    }
    void set(const char* name, int v) {
        propSetInt(reinterpret_cast<OfxPropertySetHandle>(&effect.params.params.at(name).props), kOfxParamPropDefault,
                   0, v);
    }
    // What the Inspector shows: the row with the recorded focal length, and whether the field
    // for entering one is there
    bool shows_focal_length(const std::string& expected, bool field) {
        const std::string text = effect.params.params.at("recorded_focal_length").props.props[kOfxParamPropDefault].s.at(0);
        int hidden = 0;
        propGetInt(reinterpret_cast<OfxPropertySetHandle>(&effect.params.params.at("focal_length").props),
                   kOfxParamPropSecret, 0, &hidden);
        const bool ok = text == expected && (hidden == 0) == field;
        printf("  Inspector: recorded focal length \"%s\", field for entering one %s%s\n", text.c_str(),
               hidden ? "hidden" : "shown", ok ? "" : " (WRONG)");
        return ok;
    }
    void set_file(const fs::path& path) {
        propSetString(reinterpret_cast<OfxPropertySetHandle>(&effect.props), kResolvePropSrcFilePath, 0,
                      path.u8string().c_str());
    }
};

Host* g_ui = nullptr;  // the host whose parameters the plugin changes

struct Pictures {
    PictureSize size;
    std::vector<float> in, cpu, metal;  // `metal` stays empty where there is no such path
    bool ok = false;
};

double seconds_since(std::chrono::steady_clock::time_point start) {
    return std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
}

// The file frame to show and the time at which the timeline shows it.
struct Moment {
    int frame;
    double time;
    bool fusion = false;  // the plugin is told the time only
    Moment(int f) : frame(f), time(f) {}
    Moment(int f, double t, bool on_fusion = false) : frame(f), time(t), fusion(on_fusion) {}
};

// Renders one frame through every path; the frame comes as SrcFrame, as on the Edit and Color pages.
Pictures render(Host& host, const Moment& moment, const PictureSize& size) {
    Pictures p{size, {}, {}, {}, false};
    p.in.assign(size.floats(), -7.0f);
    for (int y = 0; y < size.h; ++y)
        for (int x = 0; x < size.w; ++x) {
            float* px = &p.in[size.at(x, y)];
            px[0] = (float)x; px[1] = (float)y; px[2] = 0.0f; px[3] = 1.0f;
        }
    p.cpu.assign(p.in.size(), kUnwritten);

    PropSet args;
    OfxPropertySetHandle a = reinterpret_cast<OfxPropertySetHandle>(&args);
    propSetDouble(a, kOfxPropTime, 0, moment.time);
    if (!moment.fusion) propSetInt(a, kResolvePropSrcFrame, 0, moment.frame);
    const int window[4] = {0, 0, size.w, size.h};
    propSetIntN(a, kOfxImageEffectPropRenderWindow, 4, window);
    const double scale[2] = {size.sx, size.sy};
    propSetDoubleN(a, kOfxImageEffectPropRenderScale, 2, scale);

    Clip& source = host.effect.clips[kOfxImageEffectSimpleSourceClipName];
    Clip& output = host.effect.clips[kOfxImageEffectOutputClipName];
    set_image(source, &p.in[size.at(0, 0)], size);
    set_image(output, &p.cpu[size.at(0, 0)], size);
    propSetInt(a, kOfxImageEffectPropMetalEnabled, 0, 0);
    const auto start = std::chrono::steady_clock::now();
    const int cpu = host.call(kOfxImageEffectActionRender, &args);
    printf("  status CPU %d (%.3f s)", cpu, seconds_since(start));
    p.ok = cpu == kOfxStatOK;

#if defined(HARNESS_METAL)
    if (size.top_first) {  // not allowed for buffers of the graphics processor
        printf("\n");
        return p;
    }
    p.metal.assign(p.in.size(), kUnwritten);
    int metal = kOfxStatFailed;
    const double metal_s = render_on_metal(p.in, p.metal, [&](void* src, void* dst, void* queue) {
        set_image(source, src, size);
        set_image(output, dst, size);
        propSetInt(a, kOfxImageEffectPropMetalEnabled, 0, 1);
        propSetPointer(a, kOfxImageEffectPropMetalCommandQueue, 0, queue);
        metal = host.call(kOfxImageEffectActionRender, &args);
    });
    printf(", Metal %d (%.3f s)", metal, metal_s);
    p.ok = p.ok && metal == kOfxStatOK;
#endif
    printf("\n");
    return p;
}

// The unused end of every row belongs to the host.
bool padding_untouched(const std::vector<float>& out, const PictureSize& size) {
    for (int y = 0; y < size.h; ++y)
        for (int i = 0; i < size.pad * 4; ++i)
            if (out[size.at(size.w, y) + i] != kUnwritten) return false;
    return true;
}

// Whether the top `rows` rows of the picture look like a strip (ofx/shell/banner*.cpp): opaque, in
// the colour of its kind where no text may be, and with white letters where the title and the
// message belong. Every strip has both.
bool looks_like_strip(const Pictures& p, int rows, bool warning) {
    const PictureSize& size = p.size;
    const double em = std::max(6.0, size.h * 0.026), pad = 0.6 * em;  // the title's size, the space above it
    const float ground[] = {warning ? 0.72f : 0.10f, warning ? 0.09f : 0.12f, warning ? 0.09f : 0.15f};
    const auto pixel = [&](int x, int row) { return &p.cpu[size.at(x, size.h - 1 - row)]; };  // `row` from the top
    const auto is_ground = [&](int x, int row) {
        const float* px = pixel(x, row);
        for (int c = 0; c < 3; ++c)
            if (!(std::fabs(px[c] - ground[c]) < 0.005f)) return false;  // the macOS version draws in 8 bits
        return true;
    };
    const auto has_ink = [&](double top, double bottom, double right) {
        for (int row = (int)std::ceil(top); row < std::min(bottom, (double)rows); ++row)
            for (int x = 0; x < std::min(right, (double)size.w); ++x) {
                const float* px = pixel(x, row);
                if (std::min({px[0], px[1], px[2]}) > 0.9f) return true;
            }
        return false;
    };
    bool opaque = true, coloured = true;
    for (int row = 0; row < rows; ++row)
        for (int x = 0; x < size.w; ++x) {
            opaque = opaque && pixel(x, row)[3] == 1.0f;
            if (row == rows - 1 || x < em - 2) coloured = coloured && is_ground(x, row);
        }
    // The feet of the title's first letters. In a strip that is upside down nothing is at this height
    const bool title = has_ink(pad + 0.85 * em, pad + 0.95 * em, 5 * em);
    const bool message = has_ink(pad + 1.25 * em, rows - pad, size.w);
    printf("  %s strip: %s, %s, %s, %s\n", warning ? "red" : "dark", opaque ? "opaque" : "NOT OPAQUE",
           coloured ? "right colour" : "WRONG COLOUR", title ? "title" : "NO TITLE",
           message ? "message" : "NO MESSAGE");
    return opaque && coloured && title && message;
}

// The picture must have a strip across the top, the same on every path. Below the clip info there
// is the picture `stabilized`, below the red strip (`stabilized` null) the one that was handed over.
bool check_strip(const char* name, const Pictures& p, const Pictures* stabilized) {
    const PictureSize& size = p.size;
    const PictureSize& under_size = stabilized ? stabilized->size : size;  // may lie in memory in another way
    const std::vector<float>& under_cpu = stabilized ? stabilized->cpu : p.in;
    const std::vector<float>& under_metal = stabilized ? stabilized->metal : p.in;
    const bool metal = !p.metal.empty();
    const auto same_row = [&](const std::vector<float>& out, const std::vector<float>& other,
                              const PictureSize& other_size, int y) {
        return memcmp(&out[size.at(0, y)], &other[other_size.at(0, y)], (size_t)size.w * 4 * sizeof(float)) == 0;
    };
    int rows = 0;  // from the top that differ
    while (rows < size.h && !same_row(p.cpu, under_cpu, under_size, size.h - 1 - rows)) ++rows;
    bool rest = true, same = true;
    for (int y = 0; y < size.h; ++y) {
        if (y < size.h - rows)
            rest = rest && same_row(p.cpu, under_cpu, under_size, y) &&
                   (!metal || same_row(p.metal, under_metal, under_size, y));
        else
            same = same && (!metal || same_row(p.cpu, p.metal, size, y));
    }
    // Passing a picture through with Metal clears the unused end of the rows
    const bool padding = padding_untouched(p.cpu, size) && (!metal || !stabilized || padding_untouched(p.metal, size));
    printf("  strip of %d rows, rest of the picture %s%s%s\n", rows, rest ? "untouched" : "CHANGED",
           !metal ? "" : same ? ", Metal = CPU" : ", Metal != CPU", padding ? "" : "; WROTE INTO THE ROW PADDING");
    const bool look = looks_like_strip(p, rows, !stabilized);
    if (const char* dir = getenv("HARNESS_BANNER")) {
        if (FILE* f = fopen((std::string(dir) + "/" + name + ".ppm").c_str(), "wb")) {
            fprintf(f, "P6\n%d %d\n255\n", size.w, rows);
            for (int y = size.h - 1; y >= size.h - rows; --y)  // top row first
                for (int x = 0; x < size.w; ++x)
                    for (int c = 0; c < 3; ++c) {
                        const float v = p.cpu[size.at(x, y) + c];
                        fputc((int)std::lround(std::clamp(v, 0.0f, 1.0f) * 255), f);
                    }
            fclose(f);
        }
    }
    return p.ok && rows > 0 && rows <= size.h / 3 + 1 && rest && same && padding && look;
}

// Compares the sampled positions with the engine's at every pixel centre.
bool check_warp(const Pictures& p, const std::vector<float>& exact, int cols, int full_w, int full_h) {
    const PictureSize& size = p.size;
    const bool metal = !p.metal.empty();
    Stats cpu, metal_vs_cpu;
    const int border = 40;
    const auto expected = [&](double x_full, double y_full, int c) {  // bilinear in the 1 px map, ring of 1
        const double gx = x_full - 0.5 + 1, gy = y_full - 0.5 + 1;
        const int x0 = (int)std::floor(gx), y0 = (int)std::floor(gy);
        const double fx = gx - x0, fy = gy - y0;
        const auto at = [&](int x, int y) { return (double)exact[2 * ((size_t)y * cols + x) + c]; };
        return (at(x0, y0) * (1 - fx) + at(x0 + 1, y0) * fx) * (1 - fy) +
               (at(x0, y0 + 1) * (1 - fx) + at(x0 + 1, y0 + 1) * fx) * fy;
    };
    for (int y = border; y < size.h - border; ++y)
        for (int x = border; x < size.w - border; ++x) {
            const double x_full = (x + 0.5) / size.sx, y_full = full_h - (y + 0.5) / size.sy;
            if (x_full < 1 || y_full < 1 || x_full > full_w - 1 || y_full > full_h - 1) continue;
            const double ex = expected(x_full, y_full, 0) * size.sx - 0.5;
            const double ey = (full_h - expected(x_full, y_full, 1)) * size.sy - 0.5;
            if (ex < 8 || ey < 8 || ex > size.w - 9 || ey > size.h - 9) continue;  // filter footprint inside the image
            const size_t at = size.at(x, y);
            cpu.add(std::hypot(p.cpu[at] - ex, p.cpu[at + 1] - ey));
            if (metal) metal_vs_cpu.add(std::hypot(p.metal[at] - p.cpu[at], p.metal[at + 1] - p.cpu[at + 1]));
        }
    const bool padding = padding_untouched(p.cpu, size) && (!metal || padding_untouched(p.metal, size));
    printf("  CPU vs engine: mean %.4f px, max %.4f px over %zu pixels", cpu.mean(), cpu.max, cpu.n);
    if (metal) printf("\n  Metal vs CPU:  mean %.5f px, max %.5f px", metal_vs_cpu.mean(), metal_vs_cpu.max);
    printf("%s\n", padding ? "" : "; WROTE INTO THE ROW PADDING");
    return p.ok && cpu.n > 0 && cpu.max < 0.05 && metal_vs_cpu.max < 0.01 && padding;
}

// Opens the plugin, asks what is in it and closes it again, before anything else is done with it.
bool look_inside(const fs::path& path) {
    const Library lib = open_library(path);
    if (!lib) return false;
    auto* count = entry_point<int()>(lib, "OfxGetNumberOfPlugins");
    auto* get = entry_point<OfxPlugin*(int)>(lib, "OfxGetPlugin");
    bool ok = count && get && count() > 0;
    for (int i = 0; ok && i < count(); ++i) ok = get(i) != nullptr;
    return close_library(lib) && ok;
}

int run(const std::vector<std::string>& args) {
    if (args.size() != 4 && args.size() != 5) {
        fprintf(stderr, "usage: %s BUNDLE_BINARY CLIP FRAME [FOCAL_MM]\n", args.empty() ? "harness" : args[0].c_str());
        return 2;
    }
    setvbuf(stdout, nullptr, _IONBF, 0);
    const fs::path clip_path = fs::u8path(args[2]);
    const int W = 3840, H = 2160, frame = atoi(args[3].c_str());
    const double focal_mm = args.size() == 5 ? atof(args[4].c_str()) : 0.0;  // for a lens that records none
    // A home of its own: timeline ranges recorded on this computer would give the clip another
    // crop than its copy, and test runs do not belong into the user's log
    const fs::path home = fs::temp_directory_path() / "stabilis-harness-home";
    fs::create_directories(home);
    set_home(home);
    printf("log: %s/stabilis.log\n", stabilis::platform::log_folder().c_str());
    init_suites();
    propSetString(reinterpret_cast<OfxPropertySetHandle>(&g_host_props), kOfxPropName, 0, "Stabilis harness");
    OfxHost ofx_host{reinterpret_cast<OfxPropertySetHandle>(&g_host_props), fetchSuite};

    const fs::path plugin_path = fs::absolute(fs::u8path(args[1]));
    const bool looked = look_inside(plugin_path);
    printf("opened, asked for its plugins and closed%s\n", looked ? "" : ": FAILED");
    const Library lib = open_library(plugin_path);
    if (!lib) return 1;
    auto* count = entry_point<int()>(lib, "OfxGetNumberOfPlugins");
    auto* get = entry_point<OfxPlugin*(int)>(lib, "OfxGetPlugin");
    if (!count || !get) { fprintf(stderr, "not an OpenFX bundle\n"); return 1; }
    Host host;
    for (int i = 0; i < count(); ++i)
        if (!strcmp(get(i)->pluginIdentifier, "io.github.hocide.stabilis")) host.plugin = get(i);
    if (!host.plugin) { fprintf(stderr, "plugin not found\n"); return 1; }
    host.plugin->setHost(&ofx_host);
    g_ui = &host;
    g_param_changed = [](const char* name) {
        ++g_ui->changes;
        g_ui->changed(name, kOfxChangePluginEdited);
    };

    const int load = host.call(kOfxActionLoad, nullptr, false), describe = host.call(kOfxActionDescribe);
    PropSet ctx;
    propSetString(reinterpret_cast<OfxPropertySetHandle>(&ctx), kOfxImageEffectPropContext, 0,
                  kOfxImageEffectContextFilter);
    const int in_context = host.call(kOfxImageEffectActionDescribeInContext, &ctx);
    host.set("focal_length", focal_mm);
    host.set_file(clip_path);
    propSetDouble(reinterpret_cast<OfxPropertySetHandle>(&host.effect.clips[kOfxImageEffectSimpleSourceClipName].props),
                  kOfxImageEffectPropFrameRate, 0, 25.0);
    const int create = host.call(kOfxActionCreateInstance);
    printf("load %d, describe %d, in context %d, create %d, version %u.%u\n", load, describe, in_context, create,
           host.plugin->pluginVersionMajor, host.plugin->pluginVersionMinor);
    bool all = looked && load == kOfxStatOK && describe == kOfxStatOK && in_context == kOfxStatOK &&
               create == kOfxStatOK;
    const auto check = [&all](bool ok) {
        printf("  %s\n", ok ? "ok" : "FAILED");
        all = all && ok;
    };
    const PictureSize full{W, H};
    const char* unread = "not read yet";
    check(host.shows_focal_length(unread, true));

    // Expected positions from the engine, at every output pixel centre
    StabilisParams params{0.5, 1.3, 25.0, (double)W, (double)H, -1, -1, focal_mm};
    const StabilisClip* clip = stabilis_open(args[2].c_str(), &params, nullptr);
    const std::string refusal = clip ? "" : stabilis_last_error();
    const char* focal_length = stabilis_recorded_focal_length(args[2].c_str());
    const bool recorded = focal_length && *focal_length;
    const std::string shown = recorded ? focal_length : "not recorded";

    const fs::path folder = home / std::to_string(process_id());  // for the clip under other paths
    fs::create_directories(folder);
    // The clip placed at `path` must give the picture it gives at its own path
    const auto check_placed = [&](const fs::path& path, const Pictures& expected) {
        if (!place_clip(fs::absolute(clip_path), path)) return check(false);
        host.set_file(path);
        const Pictures p = render(host, frame, full);
        check(p.ok && p.cpu == expected.cpu);
        check(host.shows_focal_length(shown, !recorded));
    };
    const auto finish = [&](const Pictures& expected, const char* what) {
        printf("a path with spaces and letters outside ASCII\n");
        check_placed(folder / fs::u8path("zażółć gęślą – 1.mp4"), expected);
        std::error_code ignored;
        fs::remove_all(folder, ignored);
        check(host.call(kOfxActionDestroyInstance) == kOfxStatOK);
        printf("unload the plugin\n");
        const int unload = host.call(kOfxActionUnload, nullptr, false);
        const bool closed = close_library(lib);
        // A worker thread that is awake would crash in code that is gone. One that sleeps would not
        // be noticed, so ask the system too
        std::this_thread::sleep_for(std::chrono::milliseconds(500));
        const bool stays = in_memory(plugin_path);
        printf("  status %d, library %s, its code %s\n", unload, closed ? "closed" : "NOT CLOSED",
               stays ? "stays in memory" : "IS GONE, but the engine's threads still need it");
        check((unload == kOfxStatOK || unload == kOfxStatReplyDefault) && closed && stays);
        printf("%s%s\n", all ? "PASS" : "FAIL", what);
        return all ? 0 : 1;
    };

    if (!clip) {
        printf("the engine refuses the clip: %s\n", refusal.c_str());
        const char* must = getenv("HARNESS_MUST_STABILIZE");
        if (must && *must && strcmp(must, "0")) {
            printf("  HARNESS_MUST_STABILIZE is set: this clip has to be stabilized\n");
            check(false);
        }
        const Pictures p = render(host, frame, full);
        check(check_strip("refused", p, nullptr));
        check(host.shows_focal_length(shown, !recorded));
        printf("padded rows, the top row first in memory\n");
        check(check_strip("refused-top-first", render(host, frame, {W, H, 1.0, 1.0, 24, true}), nullptr));
        return finish(p, " (refused clip)");
    }
    printf("%s\n", stabilis_describe(clip));
    int cols = 0, rows = 0;
    stabilis_grid(clip, 1, &cols, &rows);
    std::vector<float> exact((size_t)2 * cols * rows);
    stabilis_map(clip, frame, 1, exact.data(), exact.size());

    printf("full size\n");
    const Pictures plain = render(host, frame, full);
    check(check_warp(plain, exact, cols, W, H));
    printf("half size\n");
    check(check_warp(render(host, frame, {W / 2, H / 2, 0.5, 0.5}), exact, cols, W, H));
    printf("scaled unequally\n");
    check(check_warp(render(host, frame, {1000, 560, 1000.0 / W, 560.0 / H}), exact, cols, W, H));
    printf("padded rows\n");
    check(check_warp(render(host, frame, {W, H, 1.0, 1.0, 24}), exact, cols, W, H));
    printf("padded rows, the top row first in memory\n");
    check(check_warp(render(host, frame, {W, H, 1.0, 1.0, 24, true}), exact, cols, W, H));

    printf("recorded focal length in the Inspector\n");
    check(host.shows_focal_length(shown, !recorded) && host.changes == 1);  // set once, not for every picture
    host.set("recorded_focal_length", "");
    host.changed("recorded_focal_length", kOfxChangeUserEdited);
    check(host.shows_focal_length(shown, !recorded));

    printf("clip info on the picture\n");
    host.set("show_info", 1);
    check(check_strip("info", render(host, frame, full), &plain));
    printf("the same with padded rows\n");
    check(check_strip("info-padded", render(host, frame, {W, H, 1.0, 1.0, 24}), &plain));
    printf("the same with padded rows, the top row first in memory\n");
    check(check_strip("info-top-first", render(host, frame, {W, H, 1.0, 1.0, 24, true}), &plain));
    host.set("show_info", 0);

    printf("a frame that is not in the file\n");
    Pictures p = render(host, 90000, full);
    check(check_strip("not-in-file", p, nullptr));
    printf("a vertical timeline\n");
    p = render(host, frame, {1080, 1920});
    check(check_strip("vertical", p, nullptr));
    printf("the same with padded rows, the top row first in memory\n");
    check(check_strip("vertical-top-first", render(host, frame, {1080, 1920, 1.0, 1.0, 24, true}), nullptr));
    check(host.shows_focal_length(shown, !recorded));

    printf("a file that appears later\n");
    const fs::path late = folder / "late.mp4";
    host.set_file(late);
    p = render(host, frame, full);
    check(check_strip("missing", p, nullptr));
    check(host.shows_focal_length(unread, true));
    check_placed(late, plain);

    // Only ten frames of the clip are on the timeline. The picture must be the one for the crop that
    // the engine then chooses: for these frames and half a second around them, or for the whole file
    // if that needs hardly more zoom and reduces no smoothing. The frame must be far enough from the
    // ends of the file for all cases, and not in its middle, where nothing tells which way a clip plays
    host.set_file(clip_path);
    const int file_frames = stabilis_frame_count(clip);
    const int first = frame - 4, last = frame + 5, margin = (int)std::lround(stabilis_fps(clip) / 2);
    const double n = file_frames;
    const auto planned = [&](int from, int to) {
        StabilisParams set = params;
        set.first_frame = from;
        set.last_frame = to;
        return stabilis_open(args[2].c_str(), &set, nullptr);
    };
    const StabilisClip* whole_crop = planned(0, -1);
    const StabilisClip* part_crop = planned(std::max(first - margin, 0), last + margin);
    const bool same = stabilis_zoom(whole_crop) <= stabilis_zoom(part_crop) * 1.01 &&
                      !strstr(stabilis_describe(whole_crop), "reduced in");
    printf("crop for a part: zoom %.4f for %d frames, %.4f for all %d%s\n", stabilis_zoom(part_crop),
           stabilis_analysis_frames(part_crop), stabilis_zoom(whole_crop), file_frames,
           same ? " (used for the part too)" : "");
    enum class Crop { part, whole };
    // `start`…`end`: the source range. `from`…`to`: the used part. All in the time of the render calls
    const auto part = [&](const char* name, const Moment& moment, double start, double end, double from, double to,
                          Crop crop, int offset = 0) {
        printf("%s\n", name);
        const double range[2] = {start, end}, bounds[2] = {from, to};
        propSetDoubleN(
            reinterpret_cast<OfxPropertySetHandle>(&host.effect.clips[kOfxImageEffectSimpleSourceClipName].props),
            kOfxImageEffectPropFrameRange, 2, range);
        g_bounds = bounds;
        const StabilisClip* expected = crop == Crop::part && !same ? part_crop : whole_crop;
        std::vector<float> map(exact.size());
        stabilis_map(expected, moment.frame + offset, 1, map.data(), map.size());
        host.set("frame_offset", offset);
        check(check_warp(render(host, moment, full), map, cols, W, H));
        host.set("frame_offset", 0);
        g_bounds = nullptr;
    };
    const int later = last + margin + 10;
    if (first >= 2 && later < file_frames && std::abs(2 * frame + 1 - file_frames) > 20) {
        part("a part of the clip", frame, 0, n - 1, first, last, Crop::part);
        host.set("whole_file", 1);
        part("the same with one zoom for the whole file", frame, 0, n - 1, first, last, Crop::whole);
        host.set("whole_file", 0);
        part("the same with a small frame offset", frame, 0, n - 1, first, last, Crop::part, 12);
        part("the same with a large one", frame, 0, n - 1, first, last, Crop::whole, 13);
        part("at half speed", {frame, 2.0 * frame}, 0, 2 * n - 1, 2.0 * first, 2.0 * last, Crop::part);
        part("backwards", {frame, n - 1 - frame}, 0, n - 1, n - 1 - last, n - 1 - first, Crop::part);
        part("on the Fusion page", {frame, (double)(frame - first), true}, -first, n - first, 0, last - first,
             Crop::part);
        part("the speed changes during the clip", {frame, frame + 20.0}, 0, n - 1, first, last + 20.0, Crop::whole);
        // The first frame fits a constant speed, one shortly after it does not: the crop stays. The
        // plugin takes pictures at most 3 steps apart for playback, however long this program needs
        // between them
        const Moment changed(later, frame + 2.0);
        part("the speed changes later", frame, 0, n - 1, first, last, Crop::part);
        part("a frame of the changed speed", changed, 0, n - 1, first, last, Crop::part);
        std::this_thread::sleep_for(std::chrono::milliseconds(2200));
        // as when a clip is rendered on the Deliver page after it was played
        part("the first frame after a pause", first, 0, n - 1, first, last, Crop::whole);
        part("a frame of the changed speed again", changed, 0, n - 1, first, last, Crop::whole);
    } else {
        printf("no parts: the frame is too close to an end or to the middle of the file\n");
    }
    stabilis_close(part_crop);
    stabilis_close(whole_crop);
    propReset(reinterpret_cast<OfxPropertySetHandle>(&host.effect.clips[kOfxImageEffectSimpleSourceClipName].props),
              kOfxImageEffectPropFrameRange);
    stabilis_close(clip);
    return finish(plain, "");
}

}  // namespace

#if defined(_WIN32)
int wmain(int argc, wchar_t** argv) {
    std::vector<std::string> args;
    for (int i = 0; i < argc; ++i) args.push_back(fs::path(argv[i]).u8string());
    return run(args);
}
#else
int main(int argc, char** argv) { return run({argv, argv + argc}); }
#endif
