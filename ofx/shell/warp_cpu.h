// SPDX-License-Identifier: GPL-3.0-or-later
// The warp on the processor, spread over all cores (see warp.h for the computation).

#pragma once

#include <cstddef>

#include "warp.h"

namespace stabilis {

// `src` and `dst` are the lower left pixels of RGBA float pictures; `map` is the engine's grid
// (stabilis_map). Writes only the picture, never the unused end of a row.
void warp_cpu(const float* src, float* dst, const WarpParams& params, const float* map);

}  // namespace stabilis
