# SPDX-License-Identifier: GPL-3.0-or-later
"""Residual shake of a video: how much the picture still jitters.

Global motion between consecutive frames is a similarity transform fitted with
RANSAC to KLT feature tracks (so a moving person in front does not count),
tracked at 1920×1080: at 960×540 the rotation noise floor was about 0.01°,
as large as the differences being measured.
Accumulated into a trajectory, its high-frequency part (above ~1 Hz) is the
shake left in the video; the RMS of its second difference is frame-to-frame
jitter. Pixel values are in source pixels: divided by the video's zoom
relative to the source, so a cropped (magnified) video is not penalised for
its magnification.

  python shake.py VIDEO [--zoom Z] [--start N] [--count N]
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys

import cv2
import numpy as np

SIZE = (1920, 1080)
SCALE = 3840 / SIZE[0]


def frames(path: str, start: int, count: int):
    vf = f"select=gte(n\\,{start}),scale={SIZE[0]}:{SIZE[1]}:flags=area"
    cmd = ["ffmpeg", "-v", "error", "-i", path, "-vf", vf, "-fps_mode", "passthrough"]
    if count:
        cmd += ["-frames:v", str(count)]
    cmd += ["-f", "rawvideo", "-pix_fmt", "gray", "-"]
    size = SIZE[0] * SIZE[1]
    with subprocess.Popen(cmd, stdout=subprocess.PIPE) as proc:
        while True:
            buf = proc.stdout.read(size)
            if len(buf) < size:
                return
            yield np.frombuffer(buf, np.uint8).reshape(SIZE[1], SIZE[0])


def motions(path: str, start: int, count: int, border: float = 0.0, side: str = "both") -> np.ndarray:
    """Per frame pair: dx, dy (px at UHD), rotation (deg), log scale."""
    lk = dict(winSize=(21, 21), maxLevel=3, criteria=(cv2.TERM_CRITERIA_EPS | cv2.TERM_CRITERIA_COUNT, 30, 0.01))
    out, prev = [], None
    for img in frames(path, start, count):
        if prev is not None:
            mask = None
            if border > 0:  # only the bands at the left and right, away from a subject in the middle
                mask = np.zeros_like(prev)
                b = int(SIZE[0] * border)
                if side != "right":
                    mask[:, :b] = 255
                if side != "left":
                    mask[:, -b:] = 255
            p0 = cv2.goodFeaturesToTrack(prev, maxCorners=800, qualityLevel=0.005, minDistance=12, blockSize=7, mask=mask)
            m = (0.0, 0.0, 0.0, 0.0)
            if p0 is not None and len(p0) > 20:
                p1, st, _ = cv2.calcOpticalFlowPyrLK(prev, img, p0, None, **lk)
                ok = st.ravel() == 1
                a, inl = cv2.estimateAffinePartial2D(p0[ok], p1[ok], method=cv2.RANSAC, ransacReprojThreshold=0.5)
                if a is not None:
                    # Motion of the frame centre, so rotation and zoom about the corner do not count as shift
                    c = np.array([SIZE[0] / 2, SIZE[1] / 2])
                    moved = a[:, :2] @ c + a[:, 2] - c
                    m = (moved[0] * SCALE, moved[1] * SCALE, np.degrees(np.arctan2(a[1, 0], a[0, 0])), np.log(np.hypot(a[0, 0], a[1, 0])))
            out.append(m)
        prev = img
    return np.asarray(out)


def gaussian(x: np.ndarray, sigma: float) -> np.ndarray:
    r = int(3 * sigma)
    k = np.exp(-0.5 * (np.arange(-r, r + 1) / sigma) ** 2)
    k /= k.sum()
    padded = np.pad(x, ((r, r), (0, 0)), mode="edge")
    return np.stack([np.convolve(padded[:, i], k, mode="valid") for i in range(x.shape[1])], axis=1)


def report(m: np.ndarray, zoom: float, fps: float = 25.0) -> dict:
    traj = np.cumsum(m[:, :3], axis=0)
    traj[:, :2] /= zoom
    smooth = gaussian(traj, sigma=0.16 * fps)
    high = traj - smooth  # motion faster than ~1 Hz
    sway = smooth - gaussian(traj, sigma=1.0 * fps)  # ~0.15–1 Hz
    jitter = np.diff(traj, n=2, axis=0)
    return {
        "frames": int(len(m) + 1),
        "shake_px": float(np.sqrt(np.mean(np.sum(high[:, :2] ** 2, axis=1)))),
        "shake_rot_deg": float(np.sqrt(np.mean(high[:, 2] ** 2))),
        "sway_px": float(np.sqrt(np.mean(np.sum(sway[:, :2] ** 2, axis=1)))),
        "sway_rot_deg": float(np.sqrt(np.mean(sway[:, 2] ** 2))),
        "jitter_px": float(np.sqrt(np.mean(np.sum(jitter[:, :2] ** 2, axis=1)))),
        "zoom_drift": float(np.std(np.cumsum(m[:, 3]))),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("videos", nargs="+")
    ap.add_argument("--zoom", type=float, nargs="*", help="zoom of each video relative to the source")
    ap.add_argument("--start", type=int, default=0)
    ap.add_argument("--count", type=int, default=0)
    ap.add_argument("--border", type=float, default=0.0, help="track only the outer fraction of the width on each side")
    ap.add_argument("--side", choices=["both", "left", "right"], default="both",
                    help="with --border: use one band only, when a person moves in the other")
    ap.add_argument("--save", type=str, default=None, help="save the trajectories to this .npz")
    args = ap.parse_args()
    zooms = args.zoom or [1.0] * len(args.videos)
    results, saved = {}, {}
    for path, zoom in zip(args.videos, zooms):
        m = motions(path, args.start, args.count, args.border, args.side)
        r = report(m, zoom)
        saved[path.rsplit("/", 1)[-1]] = np.cumsum(m[:, :3], axis=0) / [zoom, zoom, 1.0]
        results[path] = r
        print(f"{path.rsplit('/', 1)[-1]:<40} zoom {zoom:.3f}  shake {r['shake_px']:.2f} px / {r['shake_rot_deg']:.3f}°  "
              f"sway {r['sway_px']:.2f} px / {r['sway_rot_deg']:.3f}°  jitter {r['jitter_px']:.2f} px")
    print(json.dumps(results))
    if args.save:
        np.savez(args.save, **saved)
    return 0


if __name__ == "__main__":
    sys.exit(main())
