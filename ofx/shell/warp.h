// SPDX-License-Identifier: GPL-3.0-or-later
// The per-pixel warp shared by the Metal kernel and the CPU path.
//
// Images are OFX float RGBA with rows going up (row 0 is the bottom). The warp
// map comes from the engine (stabilis_map) in full-resolution continuous
// coordinates with y down; render scale is applied here.
#pragma once

#include <cmath>
#include <cstddef>

struct WarpParams {
    int width;       // image size in pixels (at render scale)
    int height;
    int src_row;     // row stride of the source, in RGBA pixels; on the CPU path negative if
    int dst_row;     // the top row comes first in memory
    int cols;        // warp map grid
    int rows;
    float step;      // grid step, full-resolution pixels
    float ring;      // extra grid points beyond each edge
    float scale_x;   // render scale (image pixels per full-resolution pixel); thumbnails
    float scale_y;   // may be scaled a little differently in the two directions
    float full_height;  // full-resolution frame height
};

// Metal source of the same computation (compiled at runtime).
#if defined(__APPLE__)
extern const char* kStabilisWarpMetalSource;

extern "C" bool stabilis_metal_warp(void* queue, void* src, void* dst, const float* map, size_t map_floats,
                                    const WarpParams* params, const char** error);
// Copies `rows` rows of `row` bytes and clears the rest of the `dst_size` bytes of the output.
extern "C" bool stabilis_metal_copy(void* queue, void* src, void* dst, size_t dst_size, size_t src_offset,
                                    size_t dst_offset, size_t src_row_bytes, size_t dst_row_bytes, size_t row,
                                    size_t rows);
// Copies `rows` rows of `row` bytes (the strip with text) into the image buffer `dst` from `offset` on, after the work
// already queued.
extern "C" bool stabilis_metal_overlay(void* queue, void* dst, size_t offset, size_t dst_row_bytes, const void* bytes,
                                       size_t row, size_t rows);
#endif

namespace stabilis {

// Adds a line to the plugin's log.
void log_message(const char* text);

inline void catmull_rom(float t, float w[4]) {
    const float t2 = t * t, t3 = t2 * t;
    w[0] = -0.5f * t3 + t2 - 0.5f * t;
    w[1] = 1.5f * t3 - 2.5f * t2 + 1.0f;
    w[2] = -1.5f * t3 + 2.0f * t2 + 0.5f * t;
    w[3] = 0.5f * t3 - 0.5f * t2;
}

inline float lanczos3(float x) {
    x = std::fabs(x);
    if (x < 1e-6f) return 1.0f;
    if (x >= 3.0f) return 0.0f;
    const float px = 3.14159265358979f * x;
    return 3.0f * std::sin(px) * std::sin(px / 3.0f) / (px * px);
}

// Source position (index space of the source image, rows going up) for output pixel (x, y).
inline void source_position(const WarpParams& p, const float* map, int x, int y, float* sx, float* sy) {
    const float x_full = (x + 0.5f) / p.scale_x;
    const float y_full = p.full_height - (y + 0.5f) / p.scale_y;  // y down
    const float gx = (x_full - 0.5f * p.step) / p.step + p.ring;
    const float gy = (y_full - 0.5f * p.step) / p.step + p.ring;
    const float fx = std::floor(gx), fy = std::floor(gy);
    float wx[4], wy[4];
    catmull_rom(gx - fx, wx);
    catmull_rom(gy - fy, wy);
    float qx = 0.0f, qy = 0.0f;
    for (int j = 0; j < 4; ++j) {
        int r = (int)fy + j - 1;
        r = r < 0 ? 0 : (r >= p.rows ? p.rows - 1 : r);
        for (int i = 0; i < 4; ++i) {
            int c = (int)fx + i - 1;
            c = c < 0 ? 0 : (c >= p.cols ? p.cols - 1 : c);
            const float w = wx[i] * wy[j];
            qx += map[2 * (r * p.cols + c)] * w;
            qy += map[2 * (r * p.cols + c) + 1] * w;
        }
    }
    *sx = qx * p.scale_x - 0.5f;
    *sy = (p.full_height - qy) * p.scale_y - 0.5f;
}

// Lanczos-3 sample of a float RGBA image at index-space position (sx, sy), edges clamped.
inline void sample_rgba(const float* src, const WarpParams& p, float sx, float sy, float out[4]) {
    const float fx = std::floor(sx), fy = std::floor(sy);
    float wx[6], wy[6], sum_x = 0.0f, sum_y = 0.0f;
    for (int k = 0; k < 6; ++k) {
        wx[k] = lanczos3(sx - (fx + k - 2));
        wy[k] = lanczos3(sy - (fy + k - 2));
        sum_x += wx[k];
        sum_y += wy[k];
    }
    float acc[4] = {0, 0, 0, 0};
    for (int j = 0; j < 6; ++j) {
        int r = (int)fy + j - 2;
        r = r < 0 ? 0 : (r >= p.height ? p.height - 1 : r);
        for (int i = 0; i < 6; ++i) {
            int c = (int)fx + i - 2;
            c = c < 0 ? 0 : (c >= p.width ? p.width - 1 : c);
            const float* px = src + 4 * ((ptrdiff_t)r * p.src_row + c);
            const float w = wx[i] * wy[j];
            for (int ch = 0; ch < 4; ++ch) acc[ch] += px[ch] * w;
        }
    }
    const float norm = 1.0f / (sum_x * sum_y);
    for (int ch = 0; ch < 4; ++ch) out[ch] = acc[ch] * norm;
}

}  // namespace stabilis
