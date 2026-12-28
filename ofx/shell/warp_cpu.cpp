// SPDX-License-Identifier: GPL-3.0-or-later
// See warp_cpu.h. Computes what source_position and sample_rgba of warp.h compute, but faster:
//   - along a row only x changes, so inside a cell of the map grid the source position is a
//     cubic polynomial in x;
//   - the weights of the Lanczos filter come from a table;
//   - the four channels of a pixel are one vector (SSE2 or NEON: every 64-bit processor has them).
// ofx/test/warp_test.cpp compares the two.

#include "warp_cpu.h"

#include <cstring>
#include <vector>

#include "platform.h"

#if defined(__aarch64__) || defined(_M_ARM64)
#include <arm_neon.h>
#else
#include <emmintrin.h>
#endif

namespace stabilis {

namespace {

// Four floats. Where `a` is not a number, smaller() and larger() give `b`.
#if defined(__aarch64__) || defined(_M_ARM64)
using Float4 = float32x4_t;
inline Float4 load(const float* p) { return vld1q_f32(p); }
inline void store(float* p, Float4 v) { vst1q_f32(p, v); }
inline Float4 splat(float v) { return vdupq_n_f32(v); }
inline Float4 sub(Float4 a, Float4 b) { return vsubq_f32(a, b); }
inline Float4 mul(Float4 a, Float4 b) { return vmulq_f32(a, b); }
inline Float4 mul_add(Float4 a, Float4 b, Float4 c) { return vfmaq_f32(c, a, b); }  // a · b + c
inline Float4 smaller(Float4 a, Float4 b) { return vminnmq_f32(a, b); }
inline Float4 larger(Float4 a, Float4 b) { return vmaxnmq_f32(a, b); }
// Cuts off the fractions. The whole numbers also go to `out`.
inline Float4 whole(Float4 v, int out[4]) {
    const int32x4_t i = vcvtq_s32_f32(v);
    vst1q_s32(out, i);
    return vcvtq_f32_s32(i);
}
#else
using Float4 = __m128;
inline Float4 load(const float* p) { return _mm_loadu_ps(p); }
inline void store(float* p, Float4 v) { _mm_storeu_ps(p, v); }
inline Float4 splat(float v) { return _mm_set1_ps(v); }
inline Float4 sub(Float4 a, Float4 b) { return _mm_sub_ps(a, b); }
inline Float4 mul(Float4 a, Float4 b) { return _mm_mul_ps(a, b); }
inline Float4 mul_add(Float4 a, Float4 b, Float4 c) { return _mm_add_ps(_mm_mul_ps(a, b), c); }  // a · b + c
inline Float4 smaller(Float4 a, Float4 b) { return _mm_min_ps(a, b); }
inline Float4 larger(Float4 a, Float4 b) { return _mm_max_ps(a, b); }
// Cuts off the fractions. The whole numbers also go to `out`.
inline Float4 whole(Float4 v, int out[4]) {
    const __m128i i = _mm_cvttps_epi32(v);
    _mm_storeu_si128(reinterpret_cast<__m128i*>(out), i);
    return _mm_cvtepi32_ps(i);
}
#endif

// Weights of the six taps, divided by their sum, in steps of 1/512 pixel. Linear interpolation
// between the steps is off by less than 0.000002.
constexpr int kStepBits = 9, kSteps = 1 << kStepBits;
struct FilterTable {
    alignas(16) float at[kSteps + 1][8];  // six weights and two zeros
    FilterTable() {
        for (int n = 0; n <= kSteps; ++n) {
            float sum = 0.0f;
            for (int k = 0; k < 8; ++k) {
                at[n][k] = k < 6 ? lanczos3((float)n / (float)kSteps + (float)(2 - k)) : 0.0f;
                sum += at[n][k];
            }
            for (int k = 0; k < 6; ++k) at[n][k] /= sum;
        }
    }
};

// This far outside of the picture all six taps are on the pixel at its edge.
constexpr int kOutside = 3;

inline int clamp_index(int i, int count) { return i < 0 ? 0 : (i >= count ? count - 1 : i); }

// Grid position rounded down, as a number that an int can hold. Beyond the limits all four points
// of the cubic are on the edge of the grid anyway.
inline int cell_index(float floor, int count) {
    return floor > -2.0f ? (floor < (float)count ? (int)floor : count) : -2;  // not a number: -2
}

// Where a column of the output is in the map grid: `fraction` of a step after grid column `cell`.
struct Column {
    int cell;
    float fraction;
};

struct Warp {
    const float* src;
    const float* map;
    WarpParams p;
    const FilterTable* table;
    const Column* columns;
};

// The source position inside one cell of an output row: for x and y the polynomial
// c[0] + c[1]·t + c[2]·t² + c[3]·t³ in the column's fraction t. It is kOutside too high: no
// position that matters is negative, and cutting off the fraction rounds down.
struct Cell {
    Float4 c[4];
    // `line`: the four grid rows around the output row, `weights`: their share
    Cell(const WarpParams& p, const float* const line[4], const float weights[4], int cell) {
        // Both cubics are Catmull-Rom, worked out from differences: these are small and lose no digits
        float q[4][2];
        for (int i = 0; i < 4; ++i) {
            const int at = 2 * clamp_index(cell + i - 1, p.cols);
            for (int k = 0; k < 2; ++k) {
                const float base = line[1][at + k];
                q[i][k] = base + ((line[0][at + k] - base) * weights[0] + (line[2][at + k] - base) * weights[2] +
                                  (line[3][at + k] - base) * weights[3]);
            }
        }
        const float scale[2] = {p.scale_x, -p.scale_y};  // y goes down in the map, up in the picture
        const float start[2] = {-0.5f, p.full_height * p.scale_y - 0.5f};
        float f[4][4] = {};
        for (int k = 0; k < 2; ++k) {
            const float a = q[1][k] - q[0][k], b = q[2][k] - q[1][k], d = q[3][k] - q[2][k];
            f[0][k] = q[1][k] * scale[k] + start[k] + (float)kOutside;
            f[1][k] = 0.5f * (a + b) * scale[k];
            f[2][k] = (1.5f * b - a - 0.5f * d) * scale[k];
            f[3][k] = (0.5f * (a + d) - b) * scale[k];
        }
        for (int n = 0; n < 4; ++n) c[n] = load(f[n]);
    }
};

// The filter over the 6 × 6 pixels from `from` on, `stride` floats from row to row.
inline Float4 filter(const float* from, ptrdiff_t stride, const float wx[8], const float wy[8]) {
    const Float4 w0 = splat(wx[0]), w1 = splat(wx[1]), w2 = splat(wx[2]);
    const Float4 w3 = splat(wx[3]), w4 = splat(wx[4]), w5 = splat(wx[5]);
    Float4 sum = splat(0.0f);
    for (int j = 0; j < 6; ++j) {
        const float* px = from + j * stride;
        Float4 row = mul(load(px), w0);
        row = mul_add(load(px + 4), w1, row);
        row = mul_add(load(px + 8), w2, row);
        row = mul_add(load(px + 12), w3, row);
        row = mul_add(load(px + 16), w4, row);
        row = mul_add(load(px + 20), w5, row);
        sum = mul_add(row, splat(wy[j]), sum);
    }
    return sum;
}

// The same where taps are outside of the picture and take the pixel at its edge.
Float4 filter_at_edge(const Warp& w, int left, int bottom, const float wx[8], const float wy[8]) {
    float block[6 * 6 * 4];
    for (int j = 0; j < 6; ++j) {
        const float* row = w.src + (ptrdiff_t)clamp_index(bottom + j, w.p.height) * w.p.src_row * 4;
        for (int i = 0; i < 6; ++i)
            memcpy(block + 4 * (6 * j + i), row + (ptrdiff_t)clamp_index(left + i, w.p.width) * 4, 4 * sizeof(float));
    }
    return filter(block, 6 * 4, wx, wy);
}

void warp_row(const Warp& w, int y, float* out) {
    const WarpParams& p = w.p;
    const float y_full = p.full_height - ((float)y + 0.5f) / p.scale_y;  // y down
    const float gy = (y_full - 0.5f * p.step) / p.step + p.ring, fy = std::floor(gy);
    float line_weights[4];
    catmull_rom(gy - fy, line_weights);
    const float* line[4];
    for (int j = 0; j < 4; ++j)
        line[j] = w.map + (ptrdiff_t)clamp_index(cell_index(fy, p.rows) + j - 1, p.rows) * p.cols * 2;

    const float limits[4] = {(float)(p.width + 2 * kOutside), (float)(p.height + 2 * kOutside), 0.0f, 0.0f};
    const Float4 zero = splat(0.0f), limit = load(limits), steps = splat((float)kSteps);
    const ptrdiff_t stride = (ptrdiff_t)p.src_row * 4;
    int current = w.columns[0].cell;
    Cell cell(p, line, line_weights, current);
    for (int x = 0; x < p.width; ++x) {
        if (w.columns[x].cell != current) {
            current = w.columns[x].cell;
            cell = Cell(p, line, line_weights, current);
        }
        const Float4 t = splat(w.columns[x].fraction);
        Float4 at = mul_add(mul_add(mul_add(cell.c[3], t, cell.c[2]), t, cell.c[1]), t, cell.c[0]);
        // Far outside is the same as just outside. What is not a number counts as below or left of
        // the picture, so that no such number gets into it
        at = mul(smaller(larger(at, zero), limit), steps);
        int step[4];
        float rest[4], weights[2][8];
        store(rest, sub(at, whole(at, step)));
        for (int k = 0; k < 2; ++k) {
            const float* row = w.table->at[step[k] & (kSteps - 1)];  // and the next one
            const Float4 u = splat(rest[k]), a = load(row), b = load(row + 4);
            store(weights[k], mul_add(sub(load(row + 8), a), u, a));
            store(weights[k] + 4, mul_add(sub(load(row + 12), b), u, b));
        }
        const int left = (step[0] >> kStepBits) - kOutside - 2, bottom = (step[1] >> kStepBits) - kOutside - 2;
        const bool inside = left >= 0 && bottom >= 0 && left <= p.width - 6 && bottom <= p.height - 6;
        store(out + (ptrdiff_t)x * 4,
              inside ? filter(w.src + bottom * stride + (ptrdiff_t)left * 4, stride, weights[0], weights[1])
                     : filter_at_edge(w, left, bottom, weights[0], weights[1]));
    }
}

}  // namespace

void warp_cpu(const float* src, float* dst, const WarpParams& params, const float* map) {
    if (params.width < 1) return;
    static const FilterTable table;
    std::vector<Column> columns((size_t)params.width);  // the same for every row
    for (int x = 0; x < params.width; ++x) {
        const float x_full = ((float)x + 0.5f) / params.scale_x;
        const float gx = (x_full - 0.5f * params.step) / params.step + params.ring, fx = std::floor(gx);
        columns[(size_t)x] = {cell_index(fx, params.cols), gx - fx};
    }
    const Warp warp{src, map, params, &table, columns.data()};
    platform::parallel_rows(params.height, [&](int first, int end) {
        for (int y = first; y < end; ++y) warp_row(warp, y, dst + (ptrdiff_t)y * params.dst_row * 4);
    });
}

}  // namespace stabilis
