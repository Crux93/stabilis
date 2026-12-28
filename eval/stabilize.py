# SPDX-License-Identifier: GPL-3.0-or-later
"""Prototype stabilizer and reference renderer (CPU), built on sony_model.

1. Camera orientation at the centre row of every frame, from the gyro.
2. Virtual camera path: Gaussian average on the rotation group (local tangent
   space), zero phase, so it never lags.
3. One zoom for the whole clip: the smallest that keeps every output frame
   inside the recorded picture (auto crop); if that exceeds the limit, the
   smoothing is reduced until it fits.
4. Render: for every output pixel the source position comes from the camera
   model (rolling shutter, IBIS, EIS window, mesh, bands), computed on a 16 px
   grid and interpolated; the Y, Cb and Cr planes of the 10-bit 4:2:2 source are
   resampled directly, so colour is untouched.

The engine has moved on since: its path starts from the recorded picture and
reduces smoothing only where the crop needs it (crates/core/src/path.rs), and
`stabilis render` is the reference renderer now.

  python stabilize.py CLIP.MP4 DUMP.json OUT.mov [--sigma 0.5] [--max-zoom 1.3]
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time

import cv2
import numpy as np

from numerics import qconj, qfrom_rotvec, qmul, qrotate, qto_rotvec
from sony_model import SonyClip

W, H = 3840, 2160
GRID = 16
AXES = [[-1, 0, 0], [0, -1, 0], [0, 0, 1]]  # ZV-E1 gyro → camera axes, from fidelity.py --axes-search


def centre_time(clip: SonyClip, n: int) -> float:
    origin, size = clip.window(n)
    return float(clip.row_time(n, np.array(origin[1] + size[1] / 2))[()])


def raw_path(clip: SonyClip) -> np.ndarray:
    t = np.array([centre_time(clip, n) for n in range(len(clip.frames))])
    return clip.R(t)


def smooth_path(q: np.ndarray, sigma_frames: float) -> np.ndarray:
    """Gaussian average of orientations in the tangent space of each frame."""
    if sigma_frames <= 0:
        return q.copy()
    radius = int(np.ceil(3 * sigma_frames))
    offsets = np.arange(-radius, radius + 1)
    weights = np.exp(-0.5 * (offsets / sigma_frames) ** 2)
    n = len(q)
    out = np.empty_like(q)
    for k in range(n):
        j = np.clip(k + offsets, 0, n - 1)
        rel = qto_rotvec(qmul(qconj(q[k])[None, :], q[j]))
        mean = (weights[:, None] * rel).sum(axis=0) / weights.sum()
        out[k] = qmul(q[k], qfrom_rotvec(mean))
    return out


def base_focal(clip: SonyClip, n: int) -> float:
    """Focal length in recorded video pixels: the lens focal length at the recorded scale."""
    _, size = clip.window(n)
    return clip.lenses[n].f_px * W / size[0]


def framing(clip: SonyClip, n: int) -> np.ndarray:
    """Camera-frame rotation that points the output centre where the recorded centre looks."""
    s = clip.recorded_to_physical(n, np.array([W / 2, H / 2]))
    ray = clip._unproject(n, s - clip.centre)
    z = np.array([0.0, 0.0, 1.0])
    axis = np.cross(z, ray)
    angle = np.arctan2(np.linalg.norm(axis), z @ ray)
    return qfrom_rotvec(axis / max(np.linalg.norm(axis), 1e-12) * angle)


def output_rays(points: np.ndarray, f: float) -> np.ndarray:
    v = np.concatenate([(points - [W / 2, H / 2]) / f, np.ones(points.shape[:-1] + (1,))], axis=-1)
    return v / np.linalg.norm(v, axis=-1, keepdims=True)


def source_positions(clip: SonyClip, n: int, view: np.ndarray, f: float, points: np.ndarray) -> np.ndarray:
    return clip.world_to_recorded(n, qrotate(view, output_rays(points, f)))


EDGE = np.array([[x, y] for x in (0, W / 2, W) for y in (0, H / 2, H) if not (x == W / 2 and y == H / 2)], float)
EDGE += np.sign([W / 2, H / 2] - EDGE) * 0.5  # pixel centres of the outermost pixels


def fits(clip, n, view, f, margin=4.0) -> bool:
    q = source_positions(clip, n, view, f, EDGE)
    return bool(np.all((q >= margin) & (q <= [W - margin, H - margin])))


def required_zoom(clip, n, view, f0) -> float:
    lo, hi = 1.0, 3.0
    if fits(clip, n, view, f0):
        return 1.0
    for _ in range(22):
        mid = (lo + hi) / 2
        lo, hi = (lo, mid) if fits(clip, n, view, f0 * mid) else (mid, hi)
    return hi


def plan(clip: SonyClip, sigma_s: float, max_zoom: float, fps: float, frames: range):
    raw = raw_path(clip)
    offset = framing(clip, frames.start + len(frames) // 2)
    f0 = float(np.median([base_focal(clip, n) for n in frames]))
    sigma = sigma_s * fps
    while True:
        views = qmul(smooth_path(raw, sigma), offset[None, :])
        zooms = np.array([required_zoom(clip, n, views[n], f0) for n in frames])
        zoom = float(zooms.max()) * 1.005
        print(f"  sigma {sigma / fps:.2f} s → zoom {zoom:.3f} (p50 {np.median(zooms):.3f})", flush=True)
        if zoom <= max_zoom or sigma < 0.5:
            return views, f0 * zoom, zoom, sigma / fps
        sigma *= 0.8


def render(clip: SonyClip, src: str, out: str, views: np.ndarray, f: float, frames: range):
    gx = GRID * np.arange(W // GRID) + GRID / 2
    gy = GRID * np.arange(H // GRID) + GRID / 2
    grid = np.stack(np.meshgrid(gx, gy), axis=-1)
    plane_y, plane_c = W * H * 2, (W // 2) * H * 2
    dec = subprocess.Popen(["ffmpeg", "-v", "error", "-i", src, "-vf", f"select=gte(n\\,{frames.start})", "-fps_mode", "passthrough",
                            "-frames:v", str(len(frames)), "-f", "rawvideo", "-pix_fmt", "yuv422p10le", "-"], stdout=subprocess.PIPE)
    enc = subprocess.Popen(["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "yuv422p10le", "-s", f"{W}x{H}", "-framerate", "25",
                            "-color_range", "pc", "-i", "-", "-vf", "scale=in_range=full:out_range=limited:flags=accurate_rnd",
                            "-c:v", "prores_ks", "-profile:v", "3", "-vendor", "apl0", "-pix_fmt", "yuv422p10le",
                            "-color_range", "tv", out], stdin=subprocess.PIPE)
    t0 = time.time()
    for k, n in enumerate(frames):
        buf = dec.stdout.read(plane_y + 2 * plane_c)
        if len(buf) < plane_y + 2 * plane_c:
            break
        y = np.frombuffer(buf, np.uint16, W * H).reshape(H, W)
        cb = np.frombuffer(buf, np.uint16, (W // 2) * H, plane_y).reshape(H, W // 2)
        cr = np.frombuffer(buf, np.uint16, (W // 2) * H, plane_y + plane_c).reshape(H, W // 2)
        coarse = source_positions(clip, n, views[n], f, grid) - 0.5  # OpenCV pixel-centre coordinates
        mx = cv2.resize(coarse[..., 0].astype(np.float32), (W, H), interpolation=cv2.INTER_CUBIC)
        my = cv2.resize(coarse[..., 1].astype(np.float32), (W, H), interpolation=cv2.INTER_CUBIC)
        ys = cv2.remap(y, mx, my, cv2.INTER_LANCZOS4, borderMode=cv2.BORDER_CONSTANT, borderValue=0)
        cmx, cmy = np.ascontiguousarray(mx[:, ::2] / 2), np.ascontiguousarray(my[:, ::2])
        cbs = cv2.remap(cb, cmx, cmy, cv2.INTER_LANCZOS4, borderMode=cv2.BORDER_CONSTANT, borderValue=512)
        crs = cv2.remap(cr, cmx, cmy, cv2.INTER_LANCZOS4, borderMode=cv2.BORDER_CONSTANT, borderValue=512)
        enc.stdin.write(ys.tobytes() + cbs.tobytes() + crs.tobytes())
        if k % 50 == 0:
            print(f"  frame {n}: {(k + 1) / (time.time() - t0):.1f} fps", flush=True)
    enc.stdin.close()
    enc.wait()
    dec.stdout.close()
    dec.wait()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("clip")
    ap.add_argument("dump")
    ap.add_argument("out")
    ap.add_argument("--sigma", type=float, default=0.5, help="smoothing, seconds")
    ap.add_argument("--max-zoom", type=float, default=1.3)
    ap.add_argument("--start", type=int, default=0)
    ap.add_argument("--count", type=int, default=0)
    args = ap.parse_args()

    clip = SonyClip(args.dump, axes=AXES, use={"lens": False})
    clip.time_offset_ms = 0.3
    n = len(clip.frames)
    frames = range(args.start, min(n, args.start + args.count) if args.count else n)
    views, f, zoom, sigma = plan(clip, args.sigma, args.max_zoom, 25.0, frames)
    json.dump({"zoom": zoom, "sigma_s": sigma, "focal_px": f, "frames": [frames.start, frames.stop]},
              open(args.out + ".json", "w"), indent=2)
    render(clip, args.clip, args.out, views, f, frames)
    return 0


if __name__ == "__main__":
    sys.exit(main())
