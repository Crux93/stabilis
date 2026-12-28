// SPDX-License-Identifier: GPL-3.0-or-later
// Strip with text (see banner.h): CoreText lays out the text into an 8-bit RGBA
// bitmap, which is turned into the float rows of an OFX image.

#include "banner.h"

#include <algorithm>
#include <cmath>

#include <CoreGraphics/CoreGraphics.h>
#include <CoreText/CoreText.h>

namespace stabilis {

namespace {

// Releases a Core Foundation object at the end of the scope.
template <class T>
struct CF {
    T ref;
    explicit CF(T r) : ref(r) {}
    ~CF() {
        if (ref) CFRelease(ref);
    }
    CF(const CF&) = delete;
    CF& operator=(const CF&) = delete;
    operator T() const { return ref; }
};

void append(CFMutableAttributedStringRef text, const std::string& s, CTFontRef font, CGColorRef colour) {
    CF<CFStringRef> str(CFStringCreateWithCString(nullptr, s.c_str(), kCFStringEncodingUTF8));
    if (!str) return;
    const CFIndex at = CFAttributedStringGetLength(text);
    CFAttributedStringReplaceString(text, CFRangeMake(at, 0), str);
    const CFRange range = CFRangeMake(at, CFStringGetLength(str));
    CFAttributedStringSetAttribute(text, range, kCTFontAttributeName, font);
    CFAttributedStringSetAttribute(text, range, kCTForegroundColorAttributeName, colour);
}

}  // namespace

Banner make_banner(BannerStyle style, int width, int picture_height, size_t row_bytes, const std::string& title,
                   const std::string& message) {
    Banner banner;
    if (width < 1 || picture_height < 1 || row_bytes < (size_t)width * 16) return banner;
    const double size = std::max(6.0, picture_height * 0.026);  // 56 px on UHD
    const double margin = size, pad = size * 0.6;

    CF<CTFontRef> bold(CTFontCreateUIFontForLanguage(kCTFontUIFontEmphasizedSystem, size, nullptr));
    CF<CTFontRef> regular(CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, size * 0.8, nullptr));
    CF<CGColorSpaceRef> space(CGColorSpaceCreateWithName(kCGColorSpaceSRGB));
    const CGFloat white_rgba[4] = {1.0, 1.0, 1.0, 1.0};
    CF<CGColorRef> white(CGColorCreate(space, white_rgba));
    CF<CFMutableAttributedStringRef> text(CFAttributedStringCreateMutable(nullptr, 0));
    if (!bold || !regular || !space || !white || !text) return banner;
    append(text, title, bold, white);
    if (!message.empty()) append(text, "\n" + message, regular, white);

    CF<CTFramesetterRef> setter(CTFramesetterCreateWithAttributedString(text));
    if (!setter) return banner;
    const CGFloat text_width = std::max(1.0, width - 2.0 * margin);
    const CGSize fit = CTFramesetterSuggestFrameSizeWithConstraints(setter, CFRangeMake(0, 0), nullptr,
                                                                    CGSizeMake(text_width, CGFLOAT_MAX), nullptr);
    const int height = std::clamp((int)std::ceil(fit.height + 2.0 * pad), 1, std::max(1, picture_height / 3));

    // Row 0 of the bitmap is the top row
    std::vector<unsigned char> rgba((size_t)width * height * 4);
    CF<CGContextRef> ctx(CGBitmapContextCreate(rgba.data(), width, height, 8, (size_t)width * 4, space,
                                               kCGImageAlphaPremultipliedLast));
    if (!ctx) return banner;
    if (style == BannerStyle::warning) {
        CGContextSetRGBFillColor(ctx, 0.72, 0.09, 0.09, 1.0);
    } else {
        CGContextSetRGBFillColor(ctx, 0.10, 0.12, 0.15, 1.0);
    }
    CGContextFillRect(ctx, CGRectMake(0, 0, width, height));
    CF<CGMutablePathRef> path(CGPathCreateMutable());
    CGPathAddRect(path, nullptr, CGRectMake(margin, pad, text_width, height - 2.0 * pad));
    CF<CTFrameRef> frame(CTFramesetterCreateFrame(setter, CFRangeMake(0, 0), path, nullptr));
    if (!frame) return banner;
    CTFrameDraw(frame, ctx);
    CGContextFlush(ctx);

    banner.height = height;
    banner.row_bytes = row_bytes;
    banner.pixels.assign(row_bytes / 4 * height, 0.0f);
    for (int j = 0; j < height; ++j) {  // j counts from the bottom, as in OFX images
        const unsigned char* from = &rgba[(size_t)(height - 1 - j) * width * 4];
        float* to = &banner.pixels[row_bytes / 4 * j];
        for (int x = 0; x < width; ++x) {
            for (int c = 0; c < 3; ++c) to[4 * x + c] = from[4 * x + c] / 255.0f;
            to[4 * x + 3] = 1.0f;
        }
    }
    return banner;
}

}  // namespace stabilis
