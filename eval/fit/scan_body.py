# SPDX-License-Identifier: GPL-3.0-or-later
"""Single-parameter scans of the camera model for a new body, on border
features of fit and held-out segments (how the A7S III yaw scale in
crates/sony/src/model.rs was found, docs/how-it-works.md).

  python scan_body.py --fit DUMP:SEGMENT ... --check DUMP:SEGMENT ... [--base P.json]
                      [--scan gy=0.94,0.95,0.96 ...]

Each line: t_jit (px, frame-to-frame change of the residual translation) and
rot_jit (millidegrees) per segment, the summed fit cost (calibrate.cost) and
the summed held-out t_jit / rot_jit.
"""
import argparse
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from calibrate import P0, cost  # noqa: E402
from fastfit import Evaluator  # noqa: E402

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
DUMP_DIR = os.path.join(REPO, "media", "dump")

DEFAULT_SCANS = {
    "dt": [-0.5, 0.0, 0.6, 0.9, 1.5],
    "ibis_dt": [-1.0, -0.5, 0.5, 1.0],
    "ro": [0.9, 0.95, 1.05, 1.1],
    "fs": [0.98, 1.02],
    "gx": [0.96, 0.98, 1.02],
    "gy": [0.94, 0.95, 0.96, 0.98, 1.02],
    "gz": [0.96, 0.98, 1.02, 1.04],
    "ibx": [0.96, 1.02, 1.04, 1.06],
    "iby": [0.96, 1.02, 1.04],
    "ax": [-0.016, -0.008, 0.008, 0.016],
    "ay": [-0.016, -0.008, 0.008, 0.016],
    "az": [-0.016, -0.008, 0.008, 0.016],
}


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--fit", nargs="+", required=True, help="DUMP:SEGMENT pairs the choice is made on")
    ap.add_argument("--check", nargs="*", default=[], help="held-out DUMP:SEGMENT pairs")
    ap.add_argument("--base", help="parameters to scan around (JSON); default P0")
    ap.add_argument("--scan", nargs="*", help="NAME=V1,V2,... (default: every parameter)")
    args = ap.parse_args()

    base = dict(P0, **json.load(open(args.base))) if args.base else dict(P0)
    scans = DEFAULT_SCANS
    if args.scan:
        scans = {k: [float(v) for v in vals.split(",")] for k, vals in (s.split("=") for s in args.scan)}
    segs = [s.split(":") for s in args.fit + args.check]
    dumps = {d: sorted({seg for dd, seg in segs if dd == d}) for d, _ in segs}
    workers = max(1, ((os.cpu_count() or 2) - 2) // len(dumps))
    evs = {d: Evaluator(s, dump=os.path.join(DUMP_DIR, d), workers=workers) for d, s in dumps.items()}
    n_fit = len(args.fit)

    def row(label, p):
        rs = [evs[d](p, seg, "border") for d, seg in segs]
        fit_cost = sum(cost(r) for r in rs[:n_fit])
        held = rs[n_fit:]
        print(f"{label:<16} " + " | ".join(f"{r['t_jit']:.3f} {r['rot_jit_deg'] * 1000:.2f}" for r in rs)
              + f" || fit cost {fit_cost:.4f}"
              + (f"  held-out t_jit {sum(r['t_jit'] for r in held):.3f} rot_jit {sum(r['rot_jit_deg'] for r in held) * 1000:.2f}" if held else ""),
              flush=True)

    print("columns: t_jit px, rot_jit mdeg per segment:", ", ".join(seg for _, seg in segs))
    row("base", base)
    for k, values in scans.items():
        for v in values:
            row(f"{k} {v:g}", dict(base, **{k: v}))


if __name__ == "__main__":
    main()
