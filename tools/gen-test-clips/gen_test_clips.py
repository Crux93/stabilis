# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic test clips for the Resolve probe plugin.

Every frame carries its own index as a barcode, so the probe can tell which
source frame Resolve actually handed it and which part of the image it got:

- a 32-cell barcode across the middle of the frame: 24 bits of frame index
  (LSB first) plus an 8-bit checksum. Each bit is a pair of stacked cells,
  white over black for 1 and black over white for 0, so decoding only
  compares the two cells and survives any tone mapping;
- a target in each corner (white square with a black centre), to check that
  the whole frame is visible;
- a grid every 10% of the frame and the frame number in large digits, for
  people looking at the viewer.

The layout constants below are mirrored in ofx/probe/barcode.h.
"""

import argparse
import json
import subprocess
import sys
from fractions import Fraction
from pathlib import Path

import numpy as np

# Barcode layout, as fractions of the frame size (keep in sync with ofx/probe/barcode.h).
CELLS = 32  # 24 index bits + 8 checksum bits
CELL_W = 1 / 40  # cell width; cells start at 4/40 of the width
FIRST_CELL = 4
CELL_H = 1 / 16  # top cell ends and bottom cell starts at mid-height
CORNER = 1 / 12  # corner target size, relative to height
CORNER_INSET = 0.02

BACKGROUND = 96
GRID = 128


def checksum(index: int) -> int:
    """8-bit checksum of the 24-bit index: byte sum, inverted."""
    return (~((index & 0xFF) + ((index >> 8) & 0xFF) + ((index >> 16) & 0xFF))) & 0xFF


def code_bits(index: int) -> list[int]:
    word = (index & 0xFFFFFF) | (checksum(index) << 24)
    return [(word >> i) & 1 for i in range(CELLS)]


# Seven-segment glyphs: segments a, b, c, d, e, f, g.
SEGMENTS = {
    "0": "abcdef", "1": "bc", "2": "abged", "3": "abgcd", "4": "fgbc",
    "5": "afgcd", "6": "afgedc", "7": "abc", "8": "abcdefg", "9": "abcdfg",
}


def draw_digits(img: np.ndarray, text: str, x0: int, y0: int, h: int) -> None:
    w = h // 2
    t = max(2, h // 10)
    for ch in text:
        segs = SEGMENTS[ch]
        boxes = {
            "a": (x0, y0, x0 + w, y0 + t),
            "b": (x0 + w - t, y0, x0 + w, y0 + h // 2),
            "c": (x0 + w - t, y0 + h // 2, x0 + w, y0 + h),
            "d": (x0, y0 + h - t, x0 + w, y0 + h),
            "e": (x0, y0 + h // 2, x0 + t, y0 + h),
            "f": (x0, y0, x0 + t, y0 + h // 2),
            "g": (x0, y0 + h // 2 - t // 2, x0 + w, y0 + h // 2 + t - t // 2),
        }
        for s in segs:
            xa, ya, xb, yb = boxes[s]
            img[ya:yb, xa:xb] = 255
        x0 += w + t * 2


def base_frame(width: int, height: int) -> np.ndarray:
    img = np.full((height, width), BACKGROUND, np.uint8)
    for k in range(1, 10):
        img[:, round(width * k / 10)] = GRID
        img[round(height * k / 10), :] = GRID
    size = round(height * CORNER)
    inset_x, inset_y = round(width * CORNER_INSET), round(height * CORNER_INSET)
    for x in (inset_x, width - inset_x - size):
        for y in (inset_y, height - inset_y - size):
            img[y:y + size, x:x + size] = 255
            c = size // 3
            img[y + c:y + size - c, x + c:x + size - c] = 0
    return img


def frame(base: np.ndarray, index: int) -> np.ndarray:
    img = base.copy()
    height, width = img.shape
    cell_w, cell_h = width * CELL_W, height * CELL_H
    mid = height // 2
    for i, bit in enumerate(code_bits(index)):
        xa = round((FIRST_CELL + i) * cell_w)
        xb = round((FIRST_CELL + i + 1) * cell_w)
        top, bottom = (255, 0) if bit else (0, 255)
        img[round(mid - cell_h):mid, xa:xb] = top
        img[mid:round(mid + cell_h), xa:xb] = bottom
    digit_h = round(height * 0.12)
    draw_digits(img, f"{index:06d}", round(width * 0.3), round(height * 0.2), digit_h)
    return img


CLIPS = {
    # name: (width, height, fps, start timecode)
    "bar_uhd_25p": (3840, 2160, Fraction(25), "00:00:00:00"),
    "bar_uhd_25p_tc10h": (3840, 2160, Fraction(25), "10:00:00:00"),
    "bar_uhd_50p": (3840, 2160, Fraction(50), "00:00:00:00"),
    "bar_uhd_100p": (3840, 2160, Fraction(100), "00:00:00:00"),
    "bar_uhd_23976p": (3840, 2160, Fraction(24000, 1001), "00:00:00:00"),
    "bar_uhd_2997p": (3840, 2160, Fraction(30000, 1001), "00:00:00;00"),
    "bar_uhd_5994p": (3840, 2160, Fraction(60000, 1001), "00:00:00;00"),
    "bar_hd_25p": (1920, 1080, Fraction(25), "00:00:00:00"),
}


def write_clip(out_dir: Path, name: str, seconds: float) -> dict:
    width, height, fps, tc = CLIPS[name]
    frames = round(seconds * fps)
    path = out_dir / f"{name}.mov"
    cmd = [
        "ffmpeg", "-v", "error", "-y",
        "-f", "rawvideo", "-pix_fmt", "gray", "-s", f"{width}x{height}",
        "-r", f"{fps.numerator}/{fps.denominator}", "-i", "-",
        "-c:v", "libx264", "-preset", "fast", "-crf", "14", "-pix_fmt", "yuv420p",
        "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709",
        "-timecode", tc, str(path),
    ]
    base = base_frame(width, height)
    with subprocess.Popen(cmd, stdin=subprocess.PIPE) as proc:
        assert proc.stdin is not None
        for i in range(frames):
            proc.stdin.write(frame(base, i).tobytes())
        proc.stdin.close()
        if proc.wait() != 0:
            raise RuntimeError(f"ffmpeg failed for {name}")
    return {
        "file": path.name, "width": width, "height": height,
        "fps": [fps.numerator, fps.denominator], "frames": frames, "start_timecode": tc,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", type=Path, default=Path("media/test-clips"))
    parser.add_argument("--seconds", type=float, default=20.0)
    parser.add_argument("--only", nargs="*", choices=sorted(CLIPS), help="clips to generate (default: all)")
    args = parser.parse_args()

    args.out.mkdir(parents=True, exist_ok=True)
    manifest = []
    for name in args.only or CLIPS:
        print(f"{name} ...", flush=True)
        manifest.append(write_clip(args.out, name, args.seconds))
    layout = {
        "cells": CELLS, "cell_w": CELL_W, "first_cell": FIRST_CELL, "cell_h": CELL_H,
        "corner": CORNER, "corner_inset": CORNER_INSET,
    }
    (args.out / "manifest.json").write_text(json.dumps({"layout": layout, "clips": manifest}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
