// SPDX-License-Identifier: GPL-3.0-or-later
// Strip with text drawn across the top of the picture: red when a clip cannot
// be stabilized (no gyro data, a lens without a focal length, a timeline of
// another shape), so that the user sees why instead of an untouched picture;
// dark when the user asked for information about the clip.

#pragma once

#include <cstddef>
#include <string>
#include <vector>

namespace stabilis {

enum class BannerStyle { warning, info };

struct Banner {
    int height = 0;            // rows
    size_t row_bytes = 0;      // stride of `pixels`, the same as the output image's
    std::vector<float> pixels; // RGBA float, bottom row first (OFX order), opaque
};

// Lays out `title` (bold) and `message` across a picture `width` × `picture_height`
// pixels (at render scale). Empty if nothing could be drawn. Two versions: banner.cpp uses
// CoreText on macOS, banner_engine.cpp the engine's own text everywhere else.
Banner make_banner(BannerStyle style, int width, int picture_height, size_t row_bytes, const std::string& title,
                   const std::string& message);

}  // namespace stabilis
