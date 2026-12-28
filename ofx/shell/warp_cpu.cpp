// SPDX-License-Identifier: GPL-3.0-or-later
// See warp_cpu.h.

#include "warp_cpu.h"

#include "platform.h"

namespace stabilis {

void warp_cpu(const float* src, float* dst, const WarpParams& params, const float* map) {
    platform::parallel_rows(params.height, [&](int first, int end) {
        for (int y = first; y < end; ++y) {
            float* row = dst + (size_t)y * params.dst_row * 4;
            for (int x = 0; x < params.width; ++x) {
                float sx, sy;
                source_position(params, map, x, y, &sx, &sy);
                sample_rgba(src, params, sx, sy, row + 4 * x);
            }
        }
    });
}

}  // namespace stabilis
