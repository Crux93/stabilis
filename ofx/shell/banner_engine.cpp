// SPDX-License-Identifier: GPL-3.0-or-later
// Strip with text (see banner.h) for Windows and Linux: the engine draws the text with a font
// of its own, because a program there cannot count on any font. macOS uses banner.cpp.

#include "banner.h"

#include <algorithm>

#include "stabilis.h"

namespace stabilis {

Banner make_banner(BannerStyle style, int width, int picture_height, size_t row_bytes, const std::string& title,
                   const std::string& message) {
    Banner banner;
    if (width < 1 || picture_height < 1 || row_bytes < (size_t)width * 16) return banner;
    const double size = std::max(6.0, picture_height * 0.026);  // 56 px on UHD
    const int max_height = std::max(1, picture_height / 3);
    std::vector<unsigned char> coverage((size_t)width * max_height);
    const int height = stabilis_text_strip(title.c_str(), message.c_str(), width, max_height, size, size, size * 0.6,
                                           coverage.data(), coverage.size());
    if (height < 1) return banner;

    const float warning[3] = {0.72f, 0.09f, 0.09f}, info[3] = {0.10f, 0.12f, 0.15f};
    const float* ground = style == BannerStyle::warning ? warning : info;
    banner.height = height;
    banner.row_bytes = row_bytes;
    banner.pixels.assign(row_bytes / 4 * height, 0.0f);
    for (int j = 0; j < height; ++j) {  // j counts from the bottom, as in OFX images
        const unsigned char* from = &coverage[(size_t)(height - 1 - j) * width];
        float* to = &banner.pixels[row_bytes / 4 * j];
        for (int x = 0; x < width; ++x) {
            const float ink = from[x] / 255.0f;
            for (int c = 0; c < 3; ++c) to[4 * x + c] = ground[c] + (1.0f - ground[c]) * ink;
            to[4 * x + 3] = 1.0f;
        }
    }
    return banner;
}

}  // namespace stabilis
