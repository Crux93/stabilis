// SPDX-License-Identifier: GPL-3.0-or-later
// Layout of the frame-index barcode in the synthetic test clips.
// Mirrors tools/gen-test-clips/gen_test_clips.py; keep both in sync.
#pragma once

namespace barcode {

// 24 index bits followed by 8 checksum bits, LSB first. Each bit is a pair of
// stacked cells: white over black for 1, black over white for 0.
constexpr int kCells = 32;
// Cell width as a fraction of the frame width; cells start at kFirstCell widths.
constexpr double kCellW = 1.0 / 40;
constexpr int kFirstCell = 4;
// Cell height as a fraction of the frame height; the pair meets at mid-height.
constexpr double kCellH = 1.0 / 16;
// Corner targets: white square with a black centre, size relative to height.
constexpr double kCorner = 1.0 / 12;
constexpr double kCornerInset = 0.02;

inline unsigned checksum(unsigned index) {
    return ~((index & 0xFFu) + ((index >> 8) & 0xFFu) + ((index >> 16) & 0xFFu)) & 0xFFu;
}

}  // namespace barcode
