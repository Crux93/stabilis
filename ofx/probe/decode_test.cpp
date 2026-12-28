// SPDX-License-Identifier: GPL-3.0-or-later
// Checks the probe's barcode decoder outside Resolve. Reads 8-bit grey frames
// of a test clip from stdin (ffmpeg -f rawvideo -pix_fmt gray), places each one
// in OFX images the way Resolve might deliver it (full frame, letterboxed,
// pillarboxed, downscaled) and verifies that the decoded index is the frame
// number. Usage: decode_test WIDTH HEIGHT < frames.gray

#include "probe.cpp"  // NOLINT: the decoder lives in the plugin's anonymous namespace

#include <vector>

namespace {

struct Canvas {
    std::vector<float> pixels;
    Image image;

    // A width×height RGBA float image (y up) with the grey frame scaled into
    // the rectangle (x, y, w, h) given in y-down canvas pixels; the rest is black.
    Canvas(const std::vector<unsigned char>& frame, int fw, int fh, int width, int height, int x, int y, int w,
           int h) {
        pixels.assign(static_cast<size_t>(width) * height * 4, 0.0f);
        for (int row = 0; row < height; ++row) {
            for (int col = 0; col < width; ++col) {
                float* p = &pixels[(static_cast<size_t>(height - 1 - row) * width + col) * 4];
                p[3] = 1;
                if (col < x || col >= x + w || row < y || row >= y + h) continue;
                int sx = (col - x) * fw / w, sy = (row - y) * fh / h;
                p[0] = p[1] = p[2] = frame[static_cast<size_t>(sy) * fw + sx] / 255.0f;
            }
        }
        image.data = reinterpret_cast<char*>(pixels.data());
        image.bounds = {0, 0, width, height};
        image.row_bytes = width * 4 * static_cast<int>(sizeof(float));
    }
};

}  // namespace

int main(int argc, char** argv) {
    if (argc != 3) {
        fprintf(stderr, "usage: %s WIDTH HEIGHT < frames.gray\n", argv[0]);
        return 2;
    }
    const int fw = atoi(argv[1]), fh = atoi(argv[2]);
    std::vector<unsigned char> frame(static_cast<size_t>(fw) * fh);

    struct Case {
        const char* name;
        int width, height, x, y, w, h;
        int corners;
    };
    const Case cases[] = {
        {"full", fw, fh, 0, 0, fw, fh, 4},
        {"letterbox", fw, fh * 4 / 3, 0, fh / 6, fw, fh, 4},
        {"pillarbox", fw * 4 / 3, fh, fw / 6, 0, fw, fh, 4},
        {"quarter scale", fw / 4, fh / 4, 0, 0, fw / 4, fh / 4, 4},
        {"thumbnail 208x117", 208, 117, 0, 0, 208, 117, -1},
    };

    int failures = 0, frames = 0;
    for (unsigned n = 0; fread(frame.data(), 1, frame.size(), stdin) == frame.size(); ++n, ++frames) {
        for (const Case& c : cases) {
            Canvas canvas(frame, fw, fh, c.width, c.height, c.x, c.y, c.w, c.h);
            Decoded d = decode_barcode(canvas.image);
            bool ok = d.ok && d.index == n && (c.corners < 0 || d.corners_visible == c.corners);
            if (!ok) {
                ++failures;
                fprintf(stderr, "frame %u, %s: ok=%d index=%u contrast=%.3f corners=%d content=[%d %d %d %d]\n", n,
                        c.name, d.ok, d.index, d.contrast, d.corners_visible, d.content.x1, d.content.y1,
                        d.content.x2, d.content.y2);
            }
        }
    }
    printf("%d frames, %d cases each, %d failures\n", frames, static_cast<int>(sizeof cases / sizeof cases[0]),
           failures);
    return failures == 0 && frames > 0 ? 0 : 1;
}
