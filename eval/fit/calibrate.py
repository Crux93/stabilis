# SPDX-License-Identifier: GPL-3.0-or-later
"""Joint calibration of the camera model against the fidelity residual.

Coordinate descent over: global time offset, IBIS time offset, readout scale,
focal scale, IBIS shift scale (x, y), gyro axis scales (x, y, z) and a small
IMU→camera misalignment (rotation vector). Cost: frame-to-frame change of the
per-pair residual translation plus the roll residual's change at 1500 px radius,
i.e. what the jitter metric sees. Fit on one segment, report on the others.
"""
import json
import os
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from numerics import qfrom_rotvec, qrotate  # noqa: E402
from scan import OUT, base_clip, evaluate, fmt, load_pairs  # noqa: E402

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
FIT_DIR = os.path.join(REPO, "media", "fit")  # cached feature tracks and fit results (gitignored)

FIT = sys.argv[1] if len(sys.argv) > 1 else "300_300"
CHECK = ["0_299", "300_300", "600_275"]

P0 = {"dt": 0.3, "ibis_dt": 0.0, "ro": 1.0, "fs": 1.0, "ibx": 1.0, "iby": 1.0,
      "gx": 1.0, "gy": 1.0, "gz": 1.0, "ax": 0.0, "ay": 0.0, "az": 0.0}
STEP = {"dt": 0.5, "ibis_dt": 0.5, "ro": 0.05, "fs": 0.01, "ibx": 0.02, "iby": 0.02,
        "gx": 0.02, "gy": 0.02, "gz": 0.02, "ax": 0.005, "ay": 0.005, "az": 0.005}


def rotation_matrix(v):
    q = qfrom_rotvec(np.asarray(v, float))
    return np.stack([qrotate(q, e) for e in np.eye(3)], axis=1)


class Model:
    def __init__(self):
        self.clip = base_clip()
        self.f0 = [lens.f_px for lens in self.clip.lenses]
        self.ibis0 = self.clip.ibis

    def apply(self, p):
        c = self.clip
        c.time_offset_ms, c.ibis_offset_ms, c.readout_scale = p["dt"], p["ibis_dt"], p["ro"]
        c.axes = rotation_matrix([p["ax"], p["ay"], p["az"]]) @ np.diag([-p["gx"], -p["gy"], p["gz"]])
        c.reset_orientation()
        for lens, f in zip(c.lenses, self.f0):
            lens.f_px = f * p["fs"]
        t, xy, roll = self.ibis0
        c.__dict__["ibis"] = (t, xy * np.array([p["ibx"], p["iby"]]), roll)
        return c


def cost(r):
    return r["t_jit"] + np.radians(r["rot_jit_deg"]) * 1500.0


def fit(model, pairs, p, sweeps=5):
    best = cost(evaluate(model.apply(p), pairs))
    step = dict(STEP)
    for s in range(sweeps):
        for k in P0:
            for sign in (+1, -1):
                q = dict(p)
                q[k] = p[k] + sign * step[k]
                c = cost(evaluate(model.apply(q), pairs))
                if c < best - 1e-5:
                    best, p = c, q
                    break
        print(f"sweep {s + 1}: cost {best:.4f}  " + " ".join(f"{k}={v:.4g}" for k, v in p.items()), flush=True)
        step = {k: v * 0.5 for k, v in step.items()}
    return p


if __name__ == "__main__":
    model = Model()
    pairs = {name: load_pairs(f"{OUT}/pairs_{name}.npz") for name in CHECK}
    for name in CHECK:
        print(f"baseline {name:>8}:", fmt(evaluate(model.apply(P0), pairs[name])))
    p = fit(model, pairs[FIT], dict(P0))
    json.dump(p, open(f"{OUT}/calibration_{FIT}.json", "w"), indent=1)
    for name in CHECK:
        print(f"fitted   {name:>8}:", fmt(evaluate(model.apply(p), pairs[name])))
