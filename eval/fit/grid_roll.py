# SPDX-License-Identifier: GPL-3.0-or-later
"""Grid fit of the gyro roll scale and IMU misalignment, checked on held-out
segments. Without arguments it repeats the ZV-E1 fit on clips 4944 and 4940
(the calibration in crates/sony/src/model.rs); --fit/--check run it on another
body with a wider grid.

  python grid_roll.py
  python grid_roll.py --fit DUMP:SEGMENT ... --check DUMP:SEGMENT ... --out NAME

DUMP is a file name in media/dump, SEGMENT a media/fit/pairs_SEGMENT.npz.
"""
import argparse
import itertools
import json
import os
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from calibrate import P0  # noqa: E402
from fastfit import Evaluator  # noqa: E402
from scan import fmt  # noqa: E402

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
FIT_DIR = os.path.join(REPO, "media", "fit")  # cached feature tracks and fit results (gitignored)
DUMP_DIR = os.path.join(REPO, "media", "dump")

ZVE1_FIT = ["ZVE-1_20261011_4944.json:300_300", "ZVE-1_20261011_4940.json:4940_200_300"]
ZVE1_CHECK = ["ZVE-1_20261011_4944.json:0_299", "ZVE-1_20261011_4944.json:600_275"]
ZVE1_GRID = ([0.95, 0.955, 0.96, 0.965, 0.97], [0.0, 0.008, 0.016, 0.024, 0.032, 0.04],
             [-0.016, -0.008, 0.0, 0.008, 0.016], [-0.008, 0.0, 0.008, 0.016, 0.024])
WIDE_GRID = (list(np.round(np.arange(0.94, 1.0451, 0.015), 4)), list(np.round(np.arange(-0.032, 0.0321, 0.008), 4)),
             list(np.round(np.arange(-0.024, 0.0241, 0.008), 4)), list(np.round(np.arange(-0.024, 0.0241, 0.008), 4)))


def cost(r):
    return r["rot_jit_deg"] + 0.5 * r["rot_deg"] + 0.005 * r["median_rms"]


def grid_fit(total, grid):
    gz_grid, ay_grid, ax_grid, az_grid = grid
    best = min(((total(dict(P0, gz=gz, ay=ay)), dict(P0, gz=gz, ay=ay)) for gz, ay in itertools.product(gz_grid, ay_grid)),
               key=lambda x: x[0])
    print("best gz/ay:", best[1]["gz"], best[1]["ay"], f"cost {best[0]:.5f}", flush=True)
    best = min(((total(dict(best[1], ax=ax, az=az)), dict(best[1], ax=ax, az=az)) for ax, az in itertools.product(ax_grid, az_grid)),
               key=lambda x: x[0])
    c_best, p = best
    print("best ax/az:", p["ax"], p["az"], f"cost {c_best:.5f}", flush=True)
    # fine refinement of all four around the best point
    step = {"gz": 0.0025, "ay": 0.004, "ax": 0.004, "az": 0.004}
    for sweep in range(3):
        for k in step:
            for sign in (1, -1):
                q = dict(p)
                q[k] += sign * step[k]
                c = total(q)
                if c < c_best - 1e-7:
                    c_best, p = c, q
        step = {k: v * 0.5 for k, v in step.items()}
    print("refined:", {k: round(p[k], 4) for k in ("gz", "ax", "ay", "az")},
          "deg:", [round(float(np.degrees(p[k])), 2) for k in ("ax", "ay", "az")], f"cost {c_best:.5f}")
    return p


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--fit", nargs="+", help="DUMP:SEGMENT pairs to fit on (default: the ZV-E1 fit)")
    ap.add_argument("--check", nargs="*", default=[], help="held-out DUMP:SEGMENT pairs")
    ap.add_argument("--out", default="roll", help="result: media/fit/calibration_OUT.json")
    args = ap.parse_args()
    fit, check, grid = (args.fit, args.check, WIDE_GRID) if args.fit else (ZVE1_FIT, ZVE1_CHECK, ZVE1_GRID)

    split = [s.split(":") for s in fit + check]
    dumps = {d: sorted({seg for dd, seg in split if dd == d}) for d, _ in split}
    workers = max(1, ((os.cpu_count() or 2) - 2) // len(dumps))
    evs = {d: Evaluator(segs, dump=os.path.join(DUMP_DIR, d), workers=workers) for d, segs in dumps.items()}
    fit_segs = [(evs[d], seg) for d, seg in (s.split(":") for s in fit)]

    def total(p):
        return sum(cost(ev(p, s, "border")) for ev, s in fit_segs)

    p = grid_fit(total, grid)
    json.dump(p, open(f"{FIT_DIR}/calibration_{args.out}.json", "w"), indent=1)
    for d, seg in split:
        tag = "fit" if f"{d}:{seg}" in fit else "held-out"
        print(f"{seg:>15} ({tag}) baseline:", fmt(evs[d](P0, seg, "border")))
        print(f"{seg:>15} ({tag})   fitted:", fmt(evs[d](p, seg, "border")), flush=True)


if __name__ == "__main__":
    main()
