# SPDX-License-Identifier: GPL-3.0-or-later
"""Model fidelity test: does the camera model predict how the recorded image moves?

Features are tracked between consecutive source frames (KLT at half resolution,
forward-backward checked). Each feature of frame n is turned into a world ray
by the model and projected into frame n+1; the residual against the tracked
position is what the model does not explain. Nothing is smoothed or rendered.

  python fidelity.py CLIP.MP4 DUMP.json [--axes-search] [--ablation] [--fit-time]
"""

from __future__ import annotations

import argparse
import itertools
import json
import subprocess
import sys

import cv2
import numpy as np

from sony_model import SonyClip

HALF = (1920, 1080)


def frames_gray(path: str, start: int, count: int):
    """Yields (index, half-resolution 8-bit grey frame) for frames start .. start+count-1."""
    cmd = ["ffmpeg", "-v", "error", "-i", path, "-vf", f"select=gte(n\\,{start}),scale={HALF[0]}:{HALF[1]}:flags=area",
           "-fps_mode", "passthrough", "-frames:v", str(count), "-f", "rawvideo", "-pix_fmt", "gray", "-"]
    size = HALF[0] * HALF[1]
    with subprocess.Popen(cmd, stdout=subprocess.PIPE) as proc:
        n = start
        while True:
            buf = proc.stdout.read(size)
            if len(buf) < size:
                break
            yield n, np.frombuffer(buf, np.uint8).reshape(HALF[1], HALF[0])
            n += 1


def track_pairs(path: str, start: int, count: int, max_points: int = 600):
    """Tracked feature pairs per frame pair: {n: (q_n, q_n+1)} in recorded (UHD) pixel coordinates."""
    lk = dict(winSize=(21, 21), maxLevel=3, criteria=(cv2.TERM_CRITERIA_EPS | cv2.TERM_CRITERIA_COUNT, 30, 0.01))
    pairs, prev = {}, None
    for n, img in frames_gray(path, start, count + 1):
        if prev is not None:
            pn, pimg = prev
            p0 = cv2.goodFeaturesToTrack(pimg, maxCorners=max_points, qualityLevel=0.005, minDistance=25, blockSize=7)
            if p0 is not None:
                p1, st1, _ = cv2.calcOpticalFlowPyrLK(pimg, img, p0, None, **lk)
                pb, st2, _ = cv2.calcOpticalFlowPyrLK(img, pimg, p1, None, **lk)
                fb = np.linalg.norm((pb - p0).reshape(-1, 2), axis=1)
                ok = (st1.ravel() == 1) & (st2.ravel() == 1) & (fb < 0.25)
                to_uhd = lambda p: 2.0 * p.reshape(-1, 2)[ok] + 1.0
                pairs[pn] = (to_uhd(p0), to_uhd(p1))
        prev = (n, img)
    return pairs


def residuals(clip: SonyClip, pairs: dict) -> dict:
    out = {}
    for n, (q0, q1) in pairs.items():
        if n + 1 >= len(clip.frames) or len(q0) < 20:
            continue
        pred = clip.world_to_recorded(n + 1, clip.recorded_to_world(n, q0))
        out[n] = (q1 - pred, q1 - q0, q0)
    return out


def summary(res: dict) -> dict:
    """Robust residual statistics: per frame pair, the RMS of the best 70% of features (drops moving people)."""
    per_frame, motion = [], []
    for r, m, _ in res.values():
        e = np.linalg.norm(r, axis=1)
        keep = e <= np.quantile(e, 0.7)
        per_frame.append(np.sqrt(np.mean(e[keep] ** 2)))
        motion.append(np.median(np.linalg.norm(m, axis=1)))
    per_frame, motion = np.asarray(per_frame), np.asarray(motion)
    return {"pairs": len(per_frame), "median_rms_px": float(np.median(per_frame)), "p90_rms_px": float(np.quantile(per_frame, 0.9)),
            "median_source_motion_px": float(np.median(motion))}


def signed_permutations():
    for perm in itertools.permutations(range(3)):
        for signs in itertools.product((1, -1), repeat=3):
            m = np.zeros((3, 3))
            for row, (col, s) in enumerate(zip(perm, signs)):
                m[row, col] = s
            yield m


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("clip")
    ap.add_argument("dump")
    ap.add_argument("--start", type=int, default=0)
    ap.add_argument("--count", type=int, default=120)
    ap.add_argument("--axes", type=str, default=None, help="3×3 gyro→camera matrix as JSON")
    ap.add_argument("--axes-search", action="store_true")
    ap.add_argument("--ablation", action="store_true")
    ap.add_argument("--fit-time", action="store_true")
    ap.add_argument("--json", type=str, default=None)
    args = ap.parse_args()

    pairs = track_pairs(args.clip, args.start, args.count)
    print(f"tracked {len(pairs)} frame pairs, {np.mean([len(p[0]) for p in pairs.values()]):.0f} features each")
    clip = SonyClip(args.dump, axes=json.loads(args.axes) if args.axes else None)
    report = {}

    if args.axes_search:
        sub = dict(itertools.islice(pairs.items(), 0, None, 4))
        best = None
        for m in signed_permutations():
            clip.axes = m
            clip.reset_orientation()
            s = summary(residuals(clip, sub))
            if best is None or s["median_rms_px"] < best[1]:
                best = (m, s["median_rms_px"])
        clip.axes = best[0]
        clip.reset_orientation()
        print("best axes", best[0].astype(int).tolist(), f"median rms {best[1]:.3f} px")
        report["axes"] = best[0].astype(int).tolist()

    if args.fit_time:
        sub = dict(itertools.islice(pairs.items(), 0, None, 2))
        def cost(dt, scale):
            clip.time_offset_ms, clip.readout_scale = dt, scale
            return summary(residuals(clip, sub))["median_rms_px"]
        grid = [(dt, cost(dt, 1.0)) for dt in np.arange(-8.0, 8.01, 1.0)]
        dt0 = min(grid, key=lambda x: x[1])[0]
        fine = [(dt, cost(dt, 1.0)) for dt in np.arange(dt0 - 1.0, dt0 + 1.01, 0.1)]
        dt_best = min(fine, key=lambda x: x[1])[0]
        scales = [(s, cost(dt_best, s)) for s in np.arange(0.8, 1.21, 0.05)]
        s_best = min(scales, key=lambda x: x[1])[0]
        clip.time_offset_ms, clip.readout_scale = dt_best, s_best
        print(f"time offset {dt_best:+.2f} ms, readout scale {s_best:.2f}")
        report["time_offset_ms"], report["readout_scale"] = float(dt_best), float(s_best)

    full = summary(residuals(clip, pairs))
    print("full model:", json.dumps({k: round(v, 3) if isinstance(v, float) else v for k, v in full.items()}))
    report["full"] = full

    if args.ablation:
        report["ablation"] = {}
        for part in ["rs", "ibis", "roll", "window", "mesh", "bands", "lens"]:
            clip.use[part] = False
            clip.reset_orientation()
            s = summary(residuals(clip, pairs))
            clip.use[part] = True
            report["ablation"][part] = s
            print(f"  without {part:<6}: median rms {s['median_rms_px']:.3f} px (p90 {s['p90_rms_px']:.3f})")
        clip.reset_orientation()

    if args.json:
        json.dump(report, open(args.json, "w"), indent=2)
    return 0


if __name__ == "__main__":
    sys.exit(main())
