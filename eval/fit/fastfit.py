# SPDX-License-Identifier: GPL-3.0-or-later
"""Parallel fidelity evaluation: the calibration model spread over all cores.

Each worker builds the camera model and loads the cached pairs once; an
evaluation sends only the parameters and the frame numbers of its chunk.
`region` limits features to the left/right border strips (as eval/shake.py),
so a moving person in the middle does not count.
"""
import os
import sys
from concurrent.futures import ProcessPoolExecutor

import numpy as np

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
FIT_DIR = os.path.join(REPO, "media", "fit")  # cached feature tracks and fit results (gitignored)

HERE = FIT_DIR
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

_model = None
_pairs = None


def _init(segments, dump):
    global _model, _pairs
    import calibrate
    import scan
    if dump:
        scan.DUMP = dump
    _model = calibrate.Model()
    _pairs = {s: scan.load_pairs(f"{HERE}/pairs_{s}.npz") for s in segments}


def _work(args):
    from scan import similarity
    params, segment, keys, region = args
    clip = _model.apply(params)
    out = []
    for n in keys:
        q0, q1 = _pairs[segment][n]
        if region == "border":
            m = (q0[:, 0] < 960) | (q0[:, 0] > 2880)
            q0, q1 = q0[m], q1[m]
        if n + 1 >= len(clip.frames) or len(q0) < 30:
            continue
        pred = clip.world_to_recorded(n + 1, clip.recorded_to_world(n, q0))
        r = q1 - pred
        e = np.linalg.norm(r, axis=1)
        keep = e <= np.quantile(e, 0.7)
        out.append((n, float(np.sqrt(np.mean(e[keep] ** 2))), similarity(r, q0)))
    return out


class Evaluator:
    def __init__(self, segments, dump=None, workers=None):
        self.segments = segments
        self.pool = ProcessPoolExecutor(max_workers=workers or max(1, (os.cpu_count() or 2) - 2),
                                        initializer=_init, initargs=(segments, dump))
        import scan
        self.keys = {s: sorted(scan.load_pairs(f"{HERE}/pairs_{s}.npz")) for s in segments}

    def __call__(self, params, segment, region="all"):
        keys = self.keys[segment]
        chunks = [keys[i::self.pool._max_workers] for i in range(self.pool._max_workers)]
        rows = [r for part in self.pool.map(_work, [(params, segment, sorted(c), region) for c in chunks if c]) for r in part]
        rows.sort(key=lambda r: r[0])
        rms = np.array([r[1] for r in rows])
        s = np.array([r[2] for r in rows])
        contiguous = np.diff([r[0] for r in rows]) == 1
        d = np.diff(s, axis=0)[contiguous]
        return {
            "median_rms": float(np.median(rms)),
            "t_rms": float(np.sqrt(np.mean(s[:, 0] ** 2 + s[:, 1] ** 2))),
            "rot_deg": float(np.degrees(np.std(s[:, 2]))),
            "t_jit": float(np.sqrt(np.mean(d[:, 0] ** 2 + d[:, 1] ** 2))),
            "rot_jit_deg": float(np.degrees(np.std(d[:, 2]))),
            "series": s,
        }
