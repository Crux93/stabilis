# SPDX-License-Identifier: GPL-3.0-or-later
"""Band power of each model component (gyro, IBIS, window, mesh, bands, RS)
against the measured motion, on the left/right border features.

  python components.py SEGMENT [PARAMS.json]
"""
import json, os, sys
import numpy as np
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from calibrate import P0, Model
from scan import load_pairs, similarity

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
FIT_DIR = os.path.join(REPO, "media", "fit")  # cached feature tracks and fit results (gitignored)

params = dict(P0, **json.load(open(sys.argv[2]))) if len(sys.argv) > 2 else dict(P0)
model = Model()
clip = model.apply(params)
seg = sys.argv[1] if len(sys.argv) > 1 else "300_300"
pairs = load_pairs(f"{FIT_DIR}/pairs_{seg}.npz")
keys = sorted(pairs)

def predicted(use=None):
    saved = dict(clip.use)
    if use: clip.use.update(use)
    clip.reset_orientation()
    out = []
    for n in keys:
        q0, q1 = pairs[n]
        m = (q0[:, 0] < 960) | (q0[:, 0] > 2880)
        q0 = q0[m]
        p = clip.world_to_recorded(n + 1, clip.recorded_to_world(n, q0))
        out.append(similarity(p - q0, q0))
    clip.use.clear(); clip.use.update(saved); clip.reset_orientation()
    return np.array(out)

meas = []
for n in keys:
    q0, q1 = pairs[n]
    m = (q0[:, 0] < 960) | (q0[:, 0] > 2880)
    meas.append(similarity(q1[m] - q0[m], q0[m]))
meas = np.array(meas)
full = predicted()
comps = {}
for part in ["ibis", "window", "mesh", "bands", "rs"]:
    comps[part] = full - predicted({part: False})
gyro_only = predicted({"ibis": False, "window": False, "mesh": False, "bands": False})
comps["gyro(+rs)"] = gyro_only

f = np.fft.rfftfreq(len(keys), 1 / 25)
bands = [(0, 1), (1, 3), (3, 6), (6, 9), (9, 12.6)]
def band_rms(x):
    X = np.fft.rfft(x - x.mean())
    return [np.sqrt(np.sum(abs(X[(f >= a) & (f < b)]) ** 2) / len(x)) for a, b in bands]
print("band            " + "  ".join(f"{a:>4}-{b:<4}" for a, b in bands))
for ax, lab in [(0, "x"), (1, "y")]:
    for name, series in [("measured", meas), ("predicted", full), ("residual", meas - full)] + [(k, v) for k, v in comps.items()]:
        print(f"{lab} {name:<12}  " + "  ".join(f"{v:9.2f}" for v in band_rms(series[:, ax])))
    print()
np.savez(f"{FIT_DIR}/components_{seg}.npz", meas=meas, full=full, **{k.replace('(', '_').replace(')', '').replace('+', ''): v for k, v in comps.items()})
