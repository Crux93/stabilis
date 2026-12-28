# SPDX-License-Identifier: GPL-3.0-or-later
"""Scan single model parameters against the fidelity residual on cached pairs.

Cost: median per-pair RMS of the best 70% of features (as eval/fidelity.py), plus
the per-pair residual similarity (tx, ty, rot) and the RMS of its frame-to-frame
change, which is what the jitter metric sees.
"""
import os
import sys

import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from sony_model import SonyClip  # noqa: E402

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
FIT_DIR = os.path.join(REPO, "media", "fit")  # cached feature tracks and fit results (gitignored)

DUMP = sys.argv[1] if len(sys.argv) > 1 and sys.argv[1].endswith(".json") else os.path.join(REPO, "media/dump/ZVE-1_20261011_4944.json")
OUT = FIT_DIR


def load_pairs(path):
    z = np.load(path, allow_pickle=True)
    return z["pairs"].item()


def similarity(r, q0):
    c = q0 - np.array([1920.0, 1080.0])
    keep = np.ones(len(r), bool)
    for _ in range(3):
        cc = c[keep]
        A = np.zeros((2 * keep.sum(), 4))
        A[0::2, 0] = 1
        A[1::2, 1] = 1
        A[0::2, 2] = -cc[:, 1]
        A[1::2, 2] = cc[:, 0]
        A[0::2, 3] = cc[:, 0]
        A[1::2, 3] = cc[:, 1]
        x, *_ = np.linalg.lstsq(A, r[keep].reshape(-1), rcond=None)
        fit = np.stack([x[0] - x[2] * c[:, 1] + x[3] * c[:, 0], x[1] + x[2] * c[:, 0] + x[3] * c[:, 1]], axis=1)
        e = np.linalg.norm(r - fit, axis=1)
        keep = e <= np.quantile(e, 0.7)
    return x


def evaluate(clip, pairs):
    rms, sims = [], []
    for n in sorted(pairs):
        q0, q1 = pairs[n]
        if n + 1 >= len(clip.frames) or len(q0) < 30:
            continue
        pred = clip.world_to_recorded(n + 1, clip.recorded_to_world(n, q0))
        r = q1 - pred
        e = np.linalg.norm(r, axis=1)
        keep = e <= np.quantile(e, 0.7)
        rms.append(np.sqrt(np.mean(e[keep] ** 2)))
        sims.append(similarity(r, q0))
    s = np.array(sims)
    d = np.diff(s, axis=0)
    return {
        "median_rms": float(np.median(rms)),
        "t_rms": float(np.sqrt(np.mean(s[:, 0] ** 2 + s[:, 1] ** 2))),
        "rot_deg": float(np.degrees(np.std(s[:, 2]))),
        "t_jit": float(np.sqrt(np.mean(d[:, 0] ** 2 + d[:, 1] ** 2))),
        "rot_jit_deg": float(np.degrees(np.std(d[:, 2]))),
    }


def base_clip():
    clip = SonyClip(DUMP, axes=np.diag([-1.0, -1.0, 1.0]))
    # Sony's lens curve only where the camera did not correct the distortion itself (as crates/sony)
    clip.use["lens"] = clip.frames[0].get("distortion_comp") is not True
    clip.time_offset_ms = 0.3
    return clip


def fmt(r):
    return (f"median {r['median_rms']:.4f}  t {r['t_rms']:.3f}  rot {r['rot_deg']:.4f}°  "
            f"t_jit {r['t_jit']:.3f}  rot_jit {r['rot_jit_deg']:.4f}°")


if __name__ == "__main__":
    pairs = load_pairs(f"{OUT}/pairs_300_300.npz")
    what = sys.argv[-1]
    clip = base_clip()
    print("baseline:", fmt(evaluate(clip, pairs)))
    if what == "roll":
        for s in [0.0, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 30.0]:
            clip.roll_scale = s
            print(f"roll_scale {s:5.1f}:", fmt(evaluate(clip, pairs)))
    elif what == "time":
        for dt in np.arange(-2.0, 2.01, 0.5):
            clip.time_offset_ms = dt
            print(f"time_offset {dt:+.2f} ms:", fmt(evaluate(clip, pairs)))
    elif what == "ibis_time":
        for dt in [-3.0, -2.0, -1.0, -0.5, 0.0, 0.5, 1.0, 2.0]:
            clip.ibis_offset_ms = dt
            print(f"ibis_offset {dt:+.2f} ms:", fmt(evaluate(clip, pairs)))
    elif what == "readout":
        for s in [0.9, 0.95, 1.0, 1.05, 1.1]:
            clip.readout_scale = s
            print(f"readout_scale {s:.2f}:", fmt(evaluate(clip, pairs)))
    elif what == "gyro_roll":
        for s in [0.9, 0.95, 1.0, 1.05, 1.1]:
            clip.axes = np.diag([-1.0, -1.0, s])
            clip.reset_orientation()
            print(f"gyro z scale {s:.2f}:", fmt(evaluate(clip, pairs)))
