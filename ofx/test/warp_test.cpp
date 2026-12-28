// SPDX-License-Identifier: GPL-3.0-or-later
// Checks the fast warp of ofx/shell/warp_cpu.cpp against the computation it stands for:
// source_position and sample_rgba of ofx/shell/warp.h, called for every pixel. Prints what it
// checked and the time for a UHD frame, then PASS or FAIL. Needs no clip and no engine.
//   clang++ -std=c++17 -O2 -pthread -Iofx/shell ofx/test/warp_test.cpp ofx/shell/warp_cpu.cpp ofx/shell/platform.cpp

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <functional>
#include <limits>
#include <string>
#include <vector>

#include "platform.h"
#include "warp_cpu.h"

namespace {

constexpr float kNan = std::numeric_limits<float>::quiet_NaN();
constexpr float kInfinity = std::numeric_limits<float>::infinity();
constexpr float kUnused = -7.0f;  // in the unused end of the output rows, which belongs to the host

constexpr double kValueLimit = 0.002;    // difference allowed for pixel values between 0 and 1
constexpr double kPositionLimit = 0.01;  // and for the sampled position, in pixels

bool g_ok = true;

void report(bool ok, const std::string& what) {
    printf("%s  %s\n", ok ? "ok   " : "WRONG", what.c_str());
    g_ok = g_ok && ok;
}

struct Random {
    uint32_t state = 1;
    float next() {  // 0 to 1
        state = state * 1664525u + 1013904223u;
        return (float)(state >> 8) / 16777216.0f;
    }
    double between(double low, double high) { return low + (high - low) * next(); }
};

struct Size {
    int width, height;
    double scale_x = 1.0, scale_y = 1.0;  // render scale
    int src_pad = 0, dst_pad = 0;         // unused pixels at the end of every row
    int grid_less = 0;                    // columns and rows missing at the end of the map
};

WarpParams params_for(const Size& s) {
    static constexpr int kStep = 16;  // as in the plugin
    const int full_width = (int)std::lround(s.width / s.scale_x), full_height = (int)std::lround(s.height / s.scale_y);
    const auto points = [](int length) { return (length + kStep - 1) / kStep + 2; };
    return {s.width,
            s.height,
            s.width + s.src_pad,
            s.width + s.dst_pad,
            points(full_width) - s.grid_less,
            points(full_height) - s.grid_less,
            (float)kStep,
            1.0f,
            (float)s.scale_x,
            (float)s.scale_y,
            (float)full_height};
}

// Calls `set(x, y, out)` for every point of the grid with its place in the full-size picture.
std::vector<float> make_map(const WarpParams& p, const std::function<void(double x, double y, float* out)>& set) {
    std::vector<float> map((size_t)p.cols * p.rows * 2);
    for (int j = 0; j < p.rows; ++j)
        for (int i = 0; i < p.cols; ++i)
            set(p.step * (i - p.ring + 0.5), p.step * (j - p.ring + 0.5), &map[((size_t)j * p.cols + i) * 2]);
    return map;
}

struct Motion {
    double degrees, zoom;
    double shift;  // the largest one, in pixels
};

// A turned, zoomed and shifted picture with waves of a few pixels, as from a lens and a rolling shutter.
std::vector<float> smooth_map(const WarpParams& p, Random& random, const Motion& m) {
    const double w = p.width / (double)p.scale_x, h = p.full_height, turn = m.degrees * 3.14159265358979 / 180;
    const double cos_turn = std::cos(turn), sin_turn = std::sin(turn);
    const double shift_x = random.between(-m.shift, m.shift), shift_y = random.between(-m.shift, m.shift);
    const double phase_x = random.between(0, 6), phase_y = random.between(0, 6), wave = random.between(2, 6);
    return make_map(p, [&](double x, double y, float* out) {
        const double dx = (x - w / 2) / m.zoom, dy = (y - h / 2) / m.zoom;
        out[0] = (float)(w / 2 + cos_turn * dx - sin_turn * dy + shift_x + wave * std::sin(y / 90 + phase_x));
        out[1] = (float)(h / 2 + sin_turn * dx + cos_turn * dy + shift_y + wave * std::sin(x / 130 + phase_y));
    });
}

// Pictures end with the last pixel of the last row, so that a sanitizer notices any access beyond it.
size_t floats(const WarpParams& p, int row) { return ((size_t)(p.height - 1) * row + p.width) * 4; }

std::vector<float> make_source(const WarpParams& p, const std::function<void(int x, int y, float* px)>& set) {
    std::vector<float> src(floats(p, p.src_row), kNan);  // the unused end of a row must not get into the picture
    for (int y = 0; y < p.height; ++y)
        for (int x = 0; x < p.width; ++x) set(x, y, &src[((size_t)y * p.src_row + x) * 4]);
    return src;
}

// Noise is the hardest test: neighbouring pixels have nothing in common.
std::vector<float> noise(const WarpParams& p, Random& random, float low = 0.0f, float high = 1.0f) {
    return make_source(p, [&](int, int, float* px) {
        for (int c = 0; c < 4; ++c) px[c] = low + (high - low) * random.next();
    });
}

// Every pixel holds its own position, so the output shows where it was sampled.
std::vector<float> coordinates(const WarpParams& p) {
    return make_source(p, [](int x, int y, float* px) {
        px[0] = (float)x;
        px[1] = (float)y;
        px[2] = 0.0f;
        px[3] = 1.0f;
    });
}

using Warp = void (*)(const float* src, float* dst, const WarpParams& p, const float* map);

void reference(const float* src, float* dst, const WarpParams& p, const float* map) {
    stabilis::platform::parallel_rows(p.height, [&](int first, int end) {
        for (int y = first; y < end; ++y)
            for (int x = 0; x < p.width; ++x) {
                float sx, sy;
                stabilis::source_position(p, map, x, y, &sx, &sy);
                stabilis::sample_rgba(src, p, sx, sy, dst + ((size_t)y * p.dst_row + x) * 4);
            }
    });
}

std::vector<float> run(Warp warp, const WarpParams& p, const std::vector<float>& src, const std::vector<float>& map) {
    std::vector<float> dst(floats(p, p.dst_row), kUnused);
    warp(src.data(), dst.data(), p, map.data());
    return dst;
}

bool padding_untouched(const WarpParams& p, const std::vector<float>& dst) {
    for (size_t i = 0; i < dst.size(); ++i)
        if (i / 4 % p.dst_row >= (size_t)p.width && dst[i] != kUnused) return false;
    return true;
}

// Largest difference between two pictures; infinite if a value is not a number.
double difference(const WarpParams& p, const std::vector<float>& a, const std::vector<float>& b) {
    double largest = 0;
    for (int y = 0; y < p.height; ++y)
        for (int x = 0; x < p.width; ++x)
            for (int c = 0; c < 4; ++c) {
                const size_t at = ((size_t)y * p.dst_row + x) * 4 + c;
                const double d = std::fabs((double)a[at] - b[at]);
                if (!(d <= largest)) largest = std::isnan(d) ? kInfinity : d;
            }
    return largest;
}

void check(const char* name, const Size& size, const std::vector<Motion>& motions, Random& random) {
    const WarpParams p = params_for(size);
    double value = 0, hdr = 0, position = 0;
    bool clean = true;
    for (const Motion& motion : motions) {
        const std::vector<float> map = smooth_map(p, random, motion);
        const auto apart = [&](const std::vector<float>& src) {
            const std::vector<float> dst = run(stabilis::warp_cpu, p, src, map);
            clean = clean && padding_untouched(p, dst);
            return difference(p, dst, run(reference, p, src, map));
        };
        value = std::max(value, apart(noise(p, random)));
        hdr = std::max(hdr, apart(noise(p, random, -2.0f, 60.0f)) / 62);
        position = std::max(position, apart(coordinates(p)));
    }
    char text[256];
    snprintf(text, sizeof text, "%s, %d x %d: noise %.5f, HDR noise %.5f of its range, position %.5f px%s", name,
             size.width, size.height, value, hdr, position, clean ? "" : "; WROTE INTO THE ROW PADDING");
    report(value < kValueLimit && hdr < kValueLimit && position < kPositionLimit && clean, text);
}

// A map that points far away gives the pixel in that corner everywhere.
void check_far(const Size& size, Random& random) {
    const WarpParams p = params_for(size);
    const std::vector<float> src = noise(p, random);
    bool ok = true;
    for (const double distance : {1e4, 1e9, 1e20, 1e30})
        for (const double right : {-1.0, 1.0})
            for (const double down : {-1.0, 1.0}) {
                const std::vector<float> map = make_map(p, [&](double x, double y, float* out) {
                    out[0] = (float)(x + right * distance);
                    out[1] = (float)(y + down * distance);
                });
                const size_t row = down < 0 ? p.height - 1 : 0, column = right > 0 ? p.width - 1 : 0;
                std::vector<float> expected(floats(p, p.dst_row));
                for (size_t i = 0; i < expected.size(); ++i) expected[i] = src[(row * p.src_row + column) * 4 + i % 4];
                ok = ok && difference(p, run(stabilis::warp_cpu, p, src, map), expected) < 1e-5;
            }
    report(ok, "maps that point far outside, " + std::to_string(size.width) + " x " + std::to_string(size.height));
}

// Grid points that are no usable numbers spoil only the pixels around them, and even there the
// output is made of pixels of the source.
void check_wild(const Size& size, double share, Random& random) {
    const WarpParams p = params_for(size);
    const std::vector<float> src = noise(p, random);
    std::vector<float> map = smooth_map(p, random, {3, 1.1, 10}), marked = map;
    const float wild[] = {kNan, kInfinity, -kInfinity, 3.4e38f, -3.4e38f, 1e20f, -1e20f, 3e9f, -3e9f, 1e-40f};
    for (size_t i = 0; i < map.size(); ++i)
        if (random.next() < share) {
            map[i] = wild[(size_t)(random.next() * 9.99f)];
            marked[i] = kNan;
        }
    const std::vector<float> dst = run(stabilis::warp_cpu, p, src, map);
    bool ok = padding_untouched(p, dst);
    size_t compared = 0;
    for (int y = 0; y < p.height; ++y)
        for (int x = 0; x < p.width; ++x) {
            const float* px = &dst[((size_t)y * p.dst_row + x) * 4];
            for (int c = 0; c < 4; ++c) ok = ok && px[c] > -1.0f && px[c] < 2.0f;  // the filter overshoots a little
            float sx, sy, expected[4];
            stabilis::source_position(p, marked.data(), x, y, &sx, &sy);
            if (std::isnan(sx) || std::isnan(sy)) continue;  // a wild point is involved
            stabilis::sample_rgba(src.data(), p, sx, sy, expected);
            for (int c = 0; c < 4; ++c) ok = ok && std::fabs(px[c] - expected[c]) < kValueLimit;
            ++compared;
        }
    char text[160];
    snprintf(text, sizeof text, "wild map, %d x %d, %g%% of the values: %.1f%% of the pixels are not affected",
             size.width, size.height, share * 100, 100.0 * (double)compared / ((double)p.width * p.height));
    report(ok, text);
}

double milliseconds(Warp warp, const WarpParams& p, const std::vector<float>& src, const std::vector<float>& map,
                    int runs) {
    std::vector<float> dst(floats(p, p.dst_row));
    double best = 1e9;
    for (int i = 0; i < runs; ++i) {
        const auto start = std::chrono::steady_clock::now();
        warp(src.data(), dst.data(), p, map.data());
        const std::chrono::duration<double, std::milli> took = std::chrono::steady_clock::now() - start;
        best = std::min(best, took.count());
    }
    return best;
}

}  // namespace

int main() {
    Random random;
    check("no movement", {1920, 1080}, {{0, 1, 0}}, random);
    check("small movements", {3840, 2160}, {{0.7, 1.08, 30}, {-1.5, 1.3, 60}}, random);
    check("half size", {1920, 1080, 0.5, 0.5}, {{1.2, 1.1, 40}}, random);
    check("thumbnail, scaled unequally", {497, 270, 497 / 3840.0, 270 / 2160.0}, {{2, 1.2, 50}}, random);
    check("scaled unequally, padded rows", {1000, 700, 1000 / 1920.0, 700 / 1080.0, 24, 7}, {{-3, 1.05, 50}}, random);
    check("enlarged, padded rows", {1501, 900, 1.5, 1.5, 3, 0}, {{5, 0.9, 50}}, random);
    check("map smaller than the picture", {400, 300, 1, 1, 0, 0, 6}, {{1, 1, 20}}, random);
    check("strong turns", {1280, 720, 1, 1, 0, 5}, {{30, 0.8, 100}, {90, 1, 100}, {180, 1, 100}, {-135, 3, 100}},
          random);
    for (const Size& size :
         {Size{1, 1}, Size{1, 1, 1, 1, 3, 2}, Size{2, 1}, Size{1, 9}, Size{5, 5, 1, 1, 1, 1}, Size{6, 6},
          Size{7, 6, 1, 1, 2, 3}, Size{6, 7}, Size{17, 3}, Size{3, 40, 0.5, 0.25}})
        check("small picture", size, {{0, 1, 1}, {10, 1.5, 4}, {100, 0.5, 4}, {-60, 2, 4}}, random);
    for (const Size& size : {Size{1, 1}, Size{64, 40, 1, 1, 5, 9}, Size{100, 30, 0.3, 0.4}}) check_far(size, random);
    check_wild({960, 540, 1, 1, 3, 11}, 0.002, random);
    check_wild({960, 540, 0.5, 0.5}, 0.5, random);
    check_wild({5, 4}, 0.3, random);

    const WarpParams p = params_for({3840, 2160});
    const std::vector<float> src = noise(p, random), map = smooth_map(p, random, {1, 1.1, 20});
    const double fast = milliseconds(stabilis::warp_cpu, p, src, map, 10);
    const double slow = milliseconds(reference, p, src, map, 2);
    printf("3840 x 2160 on all cores of this computer: %.1f ms per frame (pixel by pixel as in warp.h: %.1f ms)\n",
           fast, slow);

    printf("%s\n", g_ok ? "PASS" : "FAIL");
    return g_ok ? 0 : 1;
}
