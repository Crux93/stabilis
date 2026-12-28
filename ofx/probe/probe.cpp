// SPDX-License-Identifier: GPL-3.0-or-later
// Stabilis probe: an OpenFX plugin that does no image processing. It records
// what DaVinci Resolve passes to an effect (page, source path, source frame,
// time, render scale, image geometry, GPU flags) and decodes the frame-index
// barcode of the synthetic test clips (tools/gen-test-clips), so the plugin's
// time and geometry rules can be based on measurements.
//
// Written against the raw OpenFX C API on purpose: the SDK's C++ wrapper drops
// Resolve's extra properties. Every action is logged as one JSON line to
// ~/Library/Logs/Stabilis/probe.jsonl.

#include <chrono>
#include <climits>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>

#include <pthread.h>
#include <sys/stat.h>
#include <unistd.h>

#include "barcode.h"
#include "ofxCore.h"
#include "ofxGPURender.h"
#include "ofxImageEffect.h"
#include "ofxTimeLine.h"
#include "resolve_ext.h"

extern "C" bool probe_metal_copy(void* queue, void* src, void* dst, size_t src_offset, size_t dst_offset,
                                 size_t src_row_bytes, size_t dst_row_bytes, size_t row_length, size_t rows);

namespace {

OfxHost* g_host = nullptr;
const OfxPropertySuiteV1* g_prop = nullptr;
const OfxImageEffectSuiteV1* g_effect = nullptr;
const OfxParameterSuiteV1* g_param = nullptr;
const OfxTimeLineSuiteV1* g_timeline = nullptr;  // null if the host has none

struct Variant {
    const char* id;
    const char* label;
    bool metal;
    const char* thread_safety;
};

constexpr Variant kVariants[] = {
    {"io.github.hocide.stabilis.probe.cpu", "Stabilis Probe (CPU)", false, kOfxImageEffectRenderInstanceSafe},
    {"io.github.hocide.stabilis.probe.metal", "Stabilis Probe (Metal)", true, kOfxImageEffectRenderInstanceSafe},
    {"io.github.hocide.stabilis.probe.metal_fs", "Stabilis Probe (Metal, fully safe)", true,
     kOfxImageEffectRenderFullySafe},
};

// ---------------------------------------------------------------- logging

class Json {
  public:
    Json& str(const char* key, const std::string& value) {
        this->key(key);
        quote(value);
        return *this;
    }
    Json& num(const char* key, double value) {
        this->key(key);
        if (std::isfinite(value)) {
            char buf[32];
            snprintf(buf, sizeof buf, "%.10g", value);
            s_ += buf;
        } else {
            s_ += "null";
        }
        return *this;
    }
    Json& integer(const char* key, long long value) {
        this->key(key);
        s_ += std::to_string(value);
        return *this;
    }
    Json& boolean(const char* key, bool value) {
        this->key(key);
        s_ += value ? "true" : "false";
        return *this;
    }
    // `value` must already be valid JSON.
    Json& raw(const char* key, const std::string& value) {
        this->key(key);
        s_ += value.empty() ? "null" : value;
        return *this;
    }
    std::string done() const { return s_ + "}"; }

    static std::string quoted(const std::string& value) {
        Json j;
        j.quote(value);
        return j.s_.substr(1);
    }

  private:
    void key(const char* key) {
        if (s_.size() > 1) s_ += ',';
        quote(key);
        s_ += ':';
    }
    void quote(const std::string& value) {
        s_ += '"';
        for (char c : value) {
            switch (c) {
                case '"': s_ += "\\\""; break;
                case '\\': s_ += "\\\\"; break;
                case '\n': s_ += "\\n"; break;
                default:
                    if (static_cast<unsigned char>(c) < 0x20) {
                        char buf[8];
                        snprintf(buf, sizeof buf, "\\u%04x", c);
                        s_ += buf;
                    } else {
                        s_ += c;
                    }
            }
        }
        s_ += '"';
    }
    std::string s_ = "{";
};

std::mutex g_log_mutex;

FILE* log_file() {
    static FILE* file = [] {
        const char* home = getenv("HOME");
        std::string dir = std::string(home ? home : "/tmp") + "/Library/Logs/Stabilis";
        mkdir(dir.c_str(), 0755);
        return fopen((dir + "/probe.jsonl").c_str(), "a");
    }();
    return file;
}

void write_log(const Json& j) {
    std::lock_guard<std::mutex> lock(g_log_mutex);
    if (FILE* f = log_file()) {
        std::string line = j.done();
        fputs(line.c_str(), f);
        fputc('\n', f);
        fflush(f);
    }
}

std::string hex_pointer(const void* p) {
    char buf[32];
    snprintf(buf, sizeof buf, "0x%llx", static_cast<unsigned long long>(reinterpret_cast<uintptr_t>(p)));
    return buf;
}

Json event(const char* plugin, const char* action, const void* handle) {
    using namespace std::chrono;
    uint64_t tid = 0;
    pthread_threadid_np(nullptr, &tid);
    Json j;
    j.num("t_ms", static_cast<double>(duration_cast<microseconds>(system_clock::now().time_since_epoch()).count()) /
                      1000.0)
        .integer("pid", getpid())
        .integer("tid", static_cast<long long>(tid))
        .str("plugin", plugin)
        .str("action", action)
        .str("handle", hex_pointer(handle));
    return j;
}

// ---------------------------------------------------------------- property dumps

enum class Type { Str, Int, Dbl, Ptr };

struct PropSpec {
    const char* name;
    Type type;
};

std::string value_json(OfxPropertySetHandle h, const char* name, Type type, int index) {
    switch (type) {
        case Type::Str: {
            char* v = nullptr;
            return g_prop->propGetString(h, name, index, &v) == kOfxStatOK && v ? Json::quoted(v) : "null";
        }
        case Type::Int: {
            int v = 0;
            return g_prop->propGetInt(h, name, index, &v) == kOfxStatOK ? std::to_string(v) : "null";
        }
        case Type::Dbl: {
            double v = 0;
            if (g_prop->propGetDouble(h, name, index, &v) != kOfxStatOK || !std::isfinite(v)) return "null";
            char buf[32];
            snprintf(buf, sizeof buf, "%.10g", v);
            return buf;
        }
        case Type::Ptr: {
            void* v = nullptr;
            return g_prop->propGetPointer(h, name, index, &v) == kOfxStatOK ? Json::quoted(hex_pointer(v)) : "null";
        }
    }
    return "null";
}

// The value of one property as JSON (an array when it has several values), or
// an empty string when the property set does not have it. Resolve reports a
// dimension of 0 for some properties that do have a value, so index 0 is
// always read.
std::string prop_json(OfxPropertySetHandle h, const char* name, Type type) {
    int n = 0;
    if (!h || g_prop->propGetDimension(h, name, &n) != kOfxStatOK) return "";
    const int count = std::max(n, 1);
    std::string out = count == 1 ? "" : "[";
    for (int i = 0; i < count; ++i) {
        if (i) out += ',';
        out += value_json(h, name, type, i);
    }
    if (count != 1) out += "]";
    return out;
}

template <size_t N>
std::string props_json(OfxPropertySetHandle h, const PropSpec (&specs)[N]) {
    Json j;
    for (const PropSpec& s : specs) {
        std::string v = prop_json(h, s.name, s.type);
        if (!v.empty()) j.raw(s.name, v);
    }
    return j.done();
}

const PropSpec kHostProps[] = {
    {kOfxPropName, Type::Str},
    {kOfxPropLabel, Type::Str},
    {kOfxPropVersion, Type::Int},
    {kOfxPropVersionLabel, Type::Str},
    {kOfxImageEffectHostPropIsBackground, Type::Int},
    {kOfxImageEffectPropSupportsMultiResolution, Type::Int},
    {kOfxImageEffectPropSupportsTiles, Type::Int},
    {kOfxImageEffectPropTemporalClipAccess, Type::Int},
    {kOfxImageEffectPropSupportedContexts, Type::Str},
    {kOfxImageEffectPropSupportedPixelDepths, Type::Str},
    {kOfxImageEffectPropSupportedComponents, Type::Str},
    {kOfxImageEffectPropMetalRenderSupported, Type::Str},
    {kOfxImageEffectPropOpenCLRenderSupported, Type::Str},
    {kOfxImageEffectPropCudaRenderSupported, Type::Str},
};

const PropSpec kInstanceProps[] = {
    {kOfxImageEffectPropContext, Type::Str},
    {kResolvePropSrcFilePath, Type::Str},
    {kOfxImageEffectPropProjectSize, Type::Dbl},
    {kOfxImageEffectPropProjectOffset, Type::Dbl},
    {kOfxImageEffectPropProjectExtent, Type::Dbl},
    {kOfxImageEffectPropProjectPixelAspectRatio, Type::Dbl},
    {kOfxImageEffectInstancePropEffectDuration, Type::Dbl},
    {kOfxImageEffectPropFrameRate, Type::Dbl},
    {kOfxImageEffectInstancePropSequentialRender, Type::Int},
    {kOfxPropIsInteractive, Type::Int},
};

const PropSpec kClipProps[] = {
    {kOfxImageEffectPropFrameRate, Type::Dbl},
    {kOfxImageEffectPropFrameRange, Type::Dbl},
    {kOfxImageEffectPropUnmappedFrameRate, Type::Dbl},
    {kOfxImageEffectPropUnmappedFrameRange, Type::Dbl},
    {kOfxImageClipPropFieldOrder, Type::Str},
    {kOfxImageEffectPropPixelDepth, Type::Str},
    {kOfxImageEffectPropComponents, Type::Str},
    {kOfxImageClipPropUnmappedPixelDepth, Type::Str},
    {kOfxImageClipPropUnmappedComponents, Type::Str},
    {kOfxImagePropPixelAspectRatio, Type::Dbl},
    {kOfxImageClipPropConnected, Type::Int},
    {kOfxImageClipPropContinuousSamples, Type::Int},
    {kOfxImageEffectPropPreMultiplication, Type::Str},
};

const PropSpec kRenderArgs[] = {
    {kOfxPropTime, Type::Dbl},
    {kResolvePropSrcFrame, Type::Int},
    {kOfxImageEffectPropFieldToRender, Type::Str},
    {kOfxImageEffectPropRenderWindow, Type::Int},
    {kOfxImageEffectPropRenderScale, Type::Dbl},
    {kOfxImageEffectPropSequentialRenderStatus, Type::Int},
    {kOfxImageEffectPropInteractiveRenderStatus, Type::Int},
    {kOfxImageEffectPropRenderQualityDraft, Type::Int},
    {kOfxImageEffectPropMetalEnabled, Type::Int},
    {kOfxImageEffectPropMetalCommandQueue, Type::Ptr},
    {kOfxImageEffectPropOpenCLEnabled, Type::Int},
    {kOfxImageEffectPropCudaEnabled, Type::Int},
};

const PropSpec kImageProps[] = {
    {kOfxImagePropUniqueIdentifier, Type::Str},
    {kOfxImagePropBounds, Type::Int},
    {kOfxImagePropRegionOfDefinition, Type::Int},
    {kOfxImagePropRowBytes, Type::Int},
    {kOfxImagePropData, Type::Ptr},
    {kOfxImageEffectPropPixelDepth, Type::Str},
    {kOfxImageEffectPropComponents, Type::Str},
    {kOfxImagePropPixelAspectRatio, Type::Dbl},
    {kOfxImageEffectPropRenderScale, Type::Dbl},
    {kOfxImagePropField, Type::Str},
    {kOfxImageEffectPropPreMultiplication, Type::Str},
};

// ---------------------------------------------------------------- instance state

struct Instance {
    std::string page;  // only available while the instance is created
};

Instance* instance_of(OfxImageEffectHandle effect) {
    OfxPropertySetHandle props = nullptr;
    void* data = nullptr;
    if (g_effect->getPropertySet(effect, &props) == kOfxStatOK)
        g_prop->propGetPointer(props, kOfxPropInstanceData, 0, &data);
    return static_cast<Instance*>(data);
}

std::string tag_param(OfxImageEffectHandle effect, double time) {
    OfxParamSetHandle params = nullptr;
    OfxParamHandle tag = nullptr;
    char* value = nullptr;
    if (g_effect->getParamSet(effect, &params) == kOfxStatOK &&
        g_param->paramGetHandle(params, "tag", &tag, nullptr) == kOfxStatOK &&
        g_param->paramGetValueAtTime(tag, time, &value) == kOfxStatOK && value)
        return value;
    return "";
}

// ---------------------------------------------------------------- CPU images

struct Image {
    char* data = nullptr;
    OfxRectI bounds{};
    int row_bytes = 0;

    bool load(OfxPropertySetHandle h) {
        void* p = nullptr;
        char* depth = nullptr;
        char* components = nullptr;
        if (!h || g_prop->propGetPointer(h, kOfxImagePropData, 0, &p) != kOfxStatOK || !p) return false;
        if (g_prop->propGetIntN(h, kOfxImagePropBounds, 4, &bounds.x1) != kOfxStatOK) return false;
        if (g_prop->propGetInt(h, kOfxImagePropRowBytes, 0, &row_bytes) != kOfxStatOK) return false;
        g_prop->propGetString(h, kOfxImageEffectPropPixelDepth, 0, &depth);
        g_prop->propGetString(h, kOfxImageEffectPropComponents, 0, &components);
        if (!depth || strcmp(depth, kOfxBitDepthFloat) != 0) return false;
        if (!components || strcmp(components, kOfxImageComponentRGBA) != 0) return false;
        data = static_cast<char*>(p);
        return true;
    }
    int width() const { return bounds.x2 - bounds.x1; }
    int height() const { return bounds.y2 - bounds.y1; }
    bool contains(int x, int y) const { return x >= bounds.x1 && x < bounds.x2 && y >= bounds.y1 && y < bounds.y2; }
    float* pixel(int x, int y) const {
        return reinterpret_cast<float*>(data + static_cast<ptrdiff_t>(y - bounds.y1) * row_bytes) +
               static_cast<ptrdiff_t>(x - bounds.x1) * 4;
    }
    double luma(int x, int y) const {
        if (!contains(x, y)) return 0;
        const float* p = pixel(x, y);
        return 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    }
    // Mean luma over a (2r+1)² neighbourhood.
    double luma_avg(int x, int y, int r) const {
        double sum = 0;
        int n = 0;
        for (int dy = -r; dy <= r; ++dy)
            for (int dx = -r; dx <= r; ++dx, ++n) sum += luma(x + dx, y + dy);
        return sum / n;
    }
};

// Result of reading the barcode. Coordinates are OFX pixel coordinates (y up).
struct Decoded {
    bool ok = false;
    unsigned index = 0;
    double contrast = 0;          // weakest top/bottom cell difference
    OfxRectI content{};           // area that is not letterbox/pillarbox black
    int corners_visible = 0;      // corner targets found where expected
};

constexpr double kBlack = 0.02;

Decoded decode_barcode(const Image& im) {
    Decoded d;
    const OfxRectI& b = im.bounds;
    // Find the picture inside any letterbox or pillarbox bars on a row and a
    // column that only cross background and grid lines in the test pattern.
    int row = b.y1 + static_cast<int>(0.3 * im.height());
    int col = b.x1 + static_cast<int>(0.2 * im.width());
    int x1 = b.x1, x2 = b.x2 - 1, y1 = b.y1, y2 = b.y2 - 1;
    while (x1 < x2 && im.luma(x1, row) < kBlack) ++x1;
    while (x2 > x1 && im.luma(x2, row) < kBlack) --x2;
    while (y1 < y2 && im.luma(col, y1) < kBlack) ++y1;
    while (y2 > y1 && im.luma(col, y2) < kBlack) --y2;
    d.content = {x1, y1, x2 + 1, y2 + 1};
    const double w = d.content.x2 - d.content.x1;
    const double h = d.content.y2 - d.content.y1;
    if (w < 16 || h < 16) return d;

    // Map frame coordinates (fractions, y down) to pixel coordinates (y up).
    auto px = [&](double fx) { return d.content.x1 + static_cast<int>(fx * w); };
    auto py = [&](double fy) { return d.content.y1 + static_cast<int>((1.0 - fy) * h); };
    const int r = std::max(1, static_cast<int>(h * barcode::kCellH / 8));

    unsigned word = 0;
    d.contrast = 1e9;
    for (int i = 0; i < barcode::kCells; ++i) {
        int x = px((barcode::kFirstCell + i + 0.5) * barcode::kCellW);
        double top = im.luma_avg(x, py(0.5 - barcode::kCellH / 2), r);
        double bottom = im.luma_avg(x, py(0.5 + barcode::kCellH / 2), r);
        if (top > bottom) word |= 1u << i;
        d.contrast = std::min(d.contrast, std::fabs(top - bottom));
    }
    d.index = word & 0xFFFFFFu;
    d.ok = d.contrast > 0.1 && (word >> 24) == barcode::checksum(d.index);

    const double size_y = barcode::kCorner;
    const double size_x = barcode::kCorner * h / w;
    const double inset_y = barcode::kCornerInset;
    for (double fx : {barcode::kCornerInset, 1.0 - barcode::kCornerInset - size_x}) {
        for (double fy : {inset_y, 1.0 - inset_y - size_y}) {
            double centre = im.luma_avg(px(fx + size_x / 2), py(fy + size_y / 2), r);
            double ring = im.luma_avg(px(fx + size_x / 6), py(fy + size_y / 6), r);
            if (ring - centre > 0.2) ++d.corners_visible;
        }
    }
    return d;
}

// ---------------------------------------------------------------- overlay text

// 3×5 glyphs, one row per entry, most significant of the low 3 bits on the left.
struct Glyph {
    char c;
    unsigned char rows[5];
};
constexpr Glyph kFont[] = {
    {'0', {7, 5, 5, 5, 7}}, {'1', {2, 6, 2, 2, 7}}, {'2', {7, 1, 7, 4, 7}}, {'3', {7, 1, 7, 1, 7}},
    {'4', {5, 5, 7, 1, 1}}, {'5', {7, 4, 7, 1, 7}}, {'6', {7, 4, 7, 5, 7}}, {'7', {7, 1, 1, 1, 1}},
    {'8', {7, 5, 7, 5, 7}}, {'9', {7, 5, 7, 1, 7}}, {'-', {0, 0, 7, 0, 0}}, {'.', {0, 0, 0, 0, 2}},
    {'E', {7, 4, 7, 4, 7}}, {'C', {7, 4, 4, 4, 7}}, {'F', {7, 4, 7, 4, 4}}, {'T', {7, 2, 2, 2, 2}},
    {'S', {7, 4, 7, 1, 7}}, {'D', {6, 5, 5, 5, 6}}, {'K', {5, 6, 4, 6, 5}}, {'?', {7, 1, 3, 0, 2}},
};

const Glyph* glyph(char c) {
    for (const Glyph& g : kFont)
        if (g.c == c) return &g;
    return nullptr;
}

// Draws white text on a black box, starting at the top-left corner (x, top).
void draw_text(const Image& im, const OfxRectI& clip, int x, int top, int scale, const std::string& text) {
    auto fill = [&](int xa, int ya, int xb, int yb, float v) {
        for (int y = std::max(ya, clip.y1); y < std::min(yb, clip.y2); ++y)
            for (int xx = std::max(xa, clip.x1); xx < std::min(xb, clip.x2); ++xx) {
                if (!im.contains(xx, y)) continue;
                float* p = im.pixel(xx, y);
                p[0] = p[1] = p[2] = v;
                p[3] = 1;
            }
    };
    const int advance = 4 * scale;
    fill(x - scale, top - 6 * scale, x + advance * static_cast<int>(text.size()), top + scale, 0);
    for (char c : text) {
        if (const Glyph* g = glyph(c)) {
            for (int row = 0; row < 5; ++row)
                for (int bit = 0; bit < 3; ++bit)
                    if (g->rows[row] & (4 >> bit))
                        fill(x + bit * scale, top - (row + 1) * scale, x + (bit + 1) * scale, top - row * scale, 1);
        }
        x += advance;
    }
}

// ---------------------------------------------------------------- actions

OfxStatus describe(const Variant& v, OfxImageEffectHandle effect) {
    OfxPropertySetHandle props = nullptr;
    g_effect->getPropertySet(effect, &props);
    g_prop->propSetString(props, kOfxPropLabel, 0, v.label);
    g_prop->propSetString(props, kOfxImageEffectPluginPropGrouping, 0, "Stabilis");
    g_prop->propSetString(props, kOfxImageEffectPropSupportedContexts, 0, kOfxImageEffectContextFilter);
    g_prop->propSetString(props, kOfxImageEffectPropSupportedContexts, 1, kOfxImageEffectContextGeneral);
    g_prop->propSetString(props, kOfxImageEffectPropSupportedPixelDepths, 0, kOfxBitDepthFloat);
    g_prop->propSetString(props, kOfxImageEffectPluginRenderThreadSafety, 0, v.thread_safety);
    g_prop->propSetInt(props, kOfxImageEffectPluginPropHostFrameThreading, 0, 0);
    g_prop->propSetInt(props, kOfxImageEffectPropSupportsTiles, 0, 0);
    g_prop->propSetInt(props, kOfxImageEffectPropTemporalClipAccess, 0, 0);
    g_prop->propSetString(props, kResolvePropNoSpatialAwareness, 0, "false");
    if (v.metal) g_prop->propSetString(props, kOfxImageEffectPropMetalRenderSupported, 0, "true");

    Json j = event(v.id, "Describe", effect);
    j.raw("host", props_json(g_host->host, kHostProps));
    write_log(j);
    return kOfxStatOK;
}

OfxStatus describe_in_context(const Variant& v, OfxImageEffectHandle effect, OfxPropertySetHandle in_args) {
    OfxPropertySetHandle clip = nullptr;
    g_effect->clipDefine(effect, kOfxImageEffectSimpleSourceClipName, &clip);
    g_prop->propSetString(clip, kOfxImageEffectPropSupportedComponents, 0, kOfxImageComponentRGBA);
    g_prop->propSetInt(clip, kOfxImageClipPropOptional, 0, 0);
    g_effect->clipDefine(effect, kOfxImageEffectOutputClipName, &clip);
    g_prop->propSetString(clip, kOfxImageEffectPropSupportedComponents, 0, kOfxImageComponentRGBA);

    OfxParamSetHandle params = nullptr;
    OfxPropertySetHandle param = nullptr;
    g_effect->getParamSet(effect, &params);
    g_param->paramDefine(params, kOfxParamTypeString, "tag", &param);
    g_prop->propSetString(param, kOfxPropLabel, 0, "Tag");
    g_prop->propSetString(param, kOfxParamPropHint, 0, "Free text written to every log line, e.g. the test case");
    g_prop->propSetString(param, kOfxParamPropScriptName, 0, "tag");
    g_prop->propSetString(param, kOfxParamPropDefault, 0, "");
    g_prop->propSetString(param, kOfxParamPropStringMode, 0, kOfxParamStringIsSingleLine);

    Json j = event(v.id, "DescribeInContext", effect);
    j.raw("in", prop_json(in_args, kOfxImageEffectPropContext, Type::Str));
    write_log(j);
    return kOfxStatOK;
}

OfxStatus create_instance(const Variant& v, OfxImageEffectHandle effect, OfxPropertySetHandle in_args) {
    auto* inst = new Instance;
    char* page = nullptr;
    const OfxStatus page_status =
        in_args ? g_prop->propGetString(in_args, kResolvePropPage, 0, &page) : kOfxStatErrBadHandle;
    if (page_status == kOfxStatOK && page) inst->page = page;
    OfxPropertySetHandle props = nullptr;
    g_effect->getPropertySet(effect, &props);
    g_prop->propSetPointer(props, kOfxPropInstanceData, 0, inst);

    OfxImageClipHandle clip = nullptr;
    OfxPropertySetHandle clip_props = nullptr;
    g_effect->clipGetHandle(effect, kOfxImageEffectSimpleSourceClipName, &clip, &clip_props);

    Json j = event(v.id, "CreateInstance", effect);
    j.str("page", inst->page)
        .boolean("in_args", in_args != nullptr)
        .integer("page_status", page_status)
        .raw("instance", props_json(props, kInstanceProps))
        .raw("source_clip", props_json(clip_props, kClipProps));
    write_log(j);
    return kOfxStatOK;
}

OfxStatus destroy_instance(const Variant& v, OfxImageEffectHandle effect) {
    Instance* inst = instance_of(effect);
    write_log(event(v.id, "DestroyInstance", effect));
    delete inst;
    return kOfxStatOK;
}

void copy_cpu(const Image& src, const Image& dst, const OfxRectI& window) {
    for (int y = window.y1; y < window.y2; ++y)
        for (int x = window.x1; x < window.x2; ++x) {
            if (!dst.contains(x, y)) continue;
            float* out = dst.pixel(x, y);
            if (src.contains(x, y)) {
                memcpy(out, src.pixel(x, y), 4 * sizeof(float));
            } else {
                out[0] = out[1] = out[2] = out[3] = 0;
            }
        }
}

bool copy_metal(void* queue, OfxPropertySetHandle src_h, OfxPropertySetHandle dst_h, const OfxRectI& window) {
    void* src = nullptr;
    void* dst = nullptr;
    OfxRectI sb{}, db{};
    int src_rb = 0, dst_rb = 0;
    g_prop->propGetPointer(src_h, kOfxImagePropData, 0, &src);
    g_prop->propGetPointer(dst_h, kOfxImagePropData, 0, &dst);
    g_prop->propGetIntN(src_h, kOfxImagePropBounds, 4, &sb.x1);
    g_prop->propGetIntN(dst_h, kOfxImagePropBounds, 4, &db.x1);
    g_prop->propGetInt(src_h, kOfxImagePropRowBytes, 0, &src_rb);
    g_prop->propGetInt(dst_h, kOfxImagePropRowBytes, 0, &dst_rb);
    const int x1 = std::max({window.x1, sb.x1, db.x1}), x2 = std::min({window.x2, sb.x2, db.x2});
    const int y1 = std::max({window.y1, sb.y1, db.y1}), y2 = std::min({window.y2, sb.y2, db.y2});
    if (!queue || !src || !dst || x2 <= x1 || y2 <= y1 || src_rb <= 0 || dst_rb <= 0) return false;
    const size_t pixel = 4 * sizeof(float);
    return probe_metal_copy(queue, src, dst, static_cast<size_t>(y1 - sb.y1) * src_rb + (x1 - sb.x1) * pixel,
                            static_cast<size_t>(y1 - db.y1) * dst_rb + (x1 - db.x1) * pixel, src_rb, dst_rb,
                            (x2 - x1) * pixel, y2 - y1);
}

// What the timeline suite says while a frame is rendered: the bounds could be the part of the clip
// that is on the timeline
std::string timeline_json(OfxImageEffectHandle effect) {
    if (!g_timeline) return "null";
    Json j;
    double now = NAN, first = NAN, last = NAN;
    j.num("time_status", g_timeline->getTime(effect, &now)).num("time", now);
    j.num("bounds_status", g_timeline->getTimeBounds(effect, &first, &last)).num("first", first).num("last", last);
    return j.done();
}

OfxStatus render(const Variant& v, OfxImageEffectHandle effect, OfxPropertySetHandle in_args) {
    double time = 0;
    g_prop->propGetDouble(in_args, kOfxPropTime, 0, &time);
    int src_frame = INT_MIN;
    const bool has_src_frame = g_prop->propGetInt(in_args, kResolvePropSrcFrame, 0, &src_frame) == kOfxStatOK;
    int metal = 0;
    g_prop->propGetInt(in_args, kOfxImageEffectPropMetalEnabled, 0, &metal);
    void* queue = nullptr;
    g_prop->propGetPointer(in_args, kOfxImageEffectPropMetalCommandQueue, 0, &queue);
    OfxRectI window{};
    g_prop->propGetIntN(in_args, kOfxImageEffectPropRenderWindow, 4, &window.x1);

    OfxPropertySetHandle props = nullptr;
    g_effect->getPropertySet(effect, &props);
    OfxImageClipHandle src_clip = nullptr, dst_clip = nullptr;
    g_effect->clipGetHandle(effect, kOfxImageEffectSimpleSourceClipName, &src_clip, nullptr);
    g_effect->clipGetHandle(effect, kOfxImageEffectOutputClipName, &dst_clip, nullptr);
    OfxPropertySetHandle src_h = nullptr, dst_h = nullptr;
    g_effect->clipGetImage(src_clip, time, nullptr, &src_h);
    g_effect->clipGetImage(dst_clip, time, nullptr, &dst_h);

    const Instance* inst = instance_of(effect);
    Json j = event(v.id, "Render", effect);
    j.str("page", inst ? inst->page : "")
        .str("tag", tag_param(effect, time))
        .raw("src_frame", has_src_frame ? std::to_string(src_frame) : "null")
        .raw("src_path", prop_json(props, kResolvePropSrcFilePath, Type::Str))
        .raw("timeline", timeline_json(effect))
        .raw("in", props_json(in_args, kRenderArgs))
        .raw("src_image", props_json(src_h, kImageProps))
        .raw("dst_image", props_json(dst_h, kImageProps));

    OfxStatus status = kOfxStatOK;
    if (!src_h || !dst_h) {
        j.str("error", "missing image");
        status = kOfxStatFailed;
    } else if (metal) {
        bool ok = copy_metal(queue, src_h, dst_h, window);
        j.str("path", "metal").boolean("copied", ok);
        if (!ok) status = kOfxStatFailed;
    } else {
        Image src, dst;
        if (!src.load(src_h) || !dst.load(dst_h)) {
            j.str("path", "cpu").str("error", "unsupported image format");
            status = kOfxStatErrUnsupported;
        } else {
            copy_cpu(src, dst, window);
            Decoded d = decode_barcode(src);
            Json bj;
            bj.boolean("ok", d.ok)
                .integer("index", d.ok ? static_cast<long long>(d.index) : -1)
                .num("contrast", d.contrast)
                .raw("content", "[" + std::to_string(d.content.x1) + "," + std::to_string(d.content.y1) + "," +
                                    std::to_string(d.content.x2) + "," + std::to_string(d.content.y2) + "]")
                .integer("corners", d.corners_visible);
            j.str("path", "cpu").raw("barcode", bj.done());

            // Burn in: page and time, then source frame, decoded frame and corners.
            const int scale = std::max(2, dst.height() / 150);
            const char page = inst && !inst->page.empty() ? inst->page[0] : '?';
            char line1[64], line2[64];
            snprintf(line1, sizeof line1, "%c T%.3f", page, time);
            snprintf(line2, sizeof line2, "S%s D%s K%d", has_src_frame ? std::to_string(src_frame).c_str() : "-",
                     d.ok ? std::to_string(d.index).c_str() : "-", d.corners_visible);
            const int x = window.x1 + 3 * scale;
            const int top = window.y2 - 3 * scale;
            draw_text(dst, window, x, top, scale, line1);
            draw_text(dst, window, x, top - 8 * scale, scale, line2);
        }
    }
    write_log(j);
    if (src_h) g_effect->clipReleaseImage(src_h);
    if (dst_h) g_effect->clipReleaseImage(dst_h);
    return status;
}

OfxStatus main_entry(const Variant& v, const char* action, const void* handle, OfxPropertySetHandle in_args,
                     OfxPropertySetHandle /*out_args*/) {
    auto effect = static_cast<OfxImageEffectHandle>(const_cast<void*>(handle));
    if (!strcmp(action, kOfxActionLoad)) {
        if (!g_host) return kOfxStatErrMissingHostFeature;
        g_prop = static_cast<const OfxPropertySuiteV1*>(g_host->fetchSuite(g_host->host, kOfxPropertySuite, 1));
        g_effect = static_cast<const OfxImageEffectSuiteV1*>(g_host->fetchSuite(g_host->host, kOfxImageEffectSuite, 1));
        g_param = static_cast<const OfxParameterSuiteV1*>(g_host->fetchSuite(g_host->host, kOfxParameterSuite, 1));
        g_timeline = static_cast<const OfxTimeLineSuiteV1*>(g_host->fetchSuite(g_host->host, kOfxTimeLineSuite, 1));
        if (!g_prop || !g_effect || !g_param) return kOfxStatErrMissingHostFeature;
        write_log(event(v.id, action, handle));
        return kOfxStatOK;
    }
    if (!g_prop || !g_effect || !g_param) return kOfxStatErrMissingHostFeature;
    if (!strcmp(action, kOfxActionDescribe)) return describe(v, effect);
    if (!strcmp(action, kOfxImageEffectActionDescribeInContext)) return describe_in_context(v, effect, in_args);
    if (!strcmp(action, kOfxActionCreateInstance)) return create_instance(v, effect, in_args);
    if (!strcmp(action, kOfxActionDestroyInstance)) return destroy_instance(v, effect);
    if (!strcmp(action, kOfxImageEffectActionRender)) return render(v, effect, in_args);

    // Everything else keeps the host's default behaviour; log what was asked.
    Json j = event(v.id, action, handle);
    if (!strcmp(action, kOfxActionInstanceChanged)) {
        j.raw("in", prop_json(in_args, kOfxPropName, Type::Str));
    } else if (!strcmp(action, kOfxImageEffectActionGetRegionOfDefinition) ||
               !strcmp(action, kOfxImageEffectActionGetRegionsOfInterest) ||
               !strcmp(action, kOfxImageEffectActionIsIdentity)) {
        j.raw("time", prop_json(in_args, kOfxPropTime, Type::Dbl))
            .raw("render_scale", prop_json(in_args, kOfxImageEffectPropRenderScale, Type::Dbl));
    }
    write_log(j);
    return kOfxStatReplyDefault;
}

template <int N>
OfxStatus entry(const char* action, const void* handle, OfxPropertySetHandle in_args, OfxPropertySetHandle out_args) {
    return main_entry(kVariants[N], action, handle, in_args, out_args);
}

void set_host(OfxHost* host) { g_host = host; }

OfxPlugin g_plugins[] = {
    {kOfxImageEffectPluginApi, 1, kVariants[0].id, 0, 1, set_host, entry<0>},
    {kOfxImageEffectPluginApi, 1, kVariants[1].id, 0, 1, set_host, entry<1>},
    {kOfxImageEffectPluginApi, 1, kVariants[2].id, 0, 1, set_host, entry<2>},
};

}  // namespace

int stabilis_probe_count() { return static_cast<int>(sizeof g_plugins / sizeof g_plugins[0]); }

OfxPlugin* stabilis_probe_plugin(int nth) {
    return nth >= 0 && nth < stabilis_probe_count() ? &g_plugins[nth] : nullptr;
}

#ifndef STABILIS_DEV_BUNDLE
extern "C" __attribute__((visibility("default"))) int OfxGetNumberOfPlugins(void) { return stabilis_probe_count(); }

extern "C" __attribute__((visibility("default"))) OfxPlugin* OfxGetPlugin(int nth) { return stabilis_probe_plugin(nth); }
#endif
