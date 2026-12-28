# SPDX-License-Identifier: GPL-3.0-or-later
"""Frequency-dependent stabilization weights for pitch and yaw, checked on
segments they were not fitted on (docs/how-it-works.md).

The path removes w(f) × the predicted motion of the picture and leaves the
rest as recorded: today w is the low-pass of the 4 Hz Gaussian of
`PathParams::keep_above_hz` in Dynamic Active and 1 in the other modes. In a
band the picture is then left with M − w·P (measured and predicted spectra,
as bands.py), whose power is lowest at w = Re(S_mp)/S_pp, the band's gain.
Weight curves (one for x and y, as the path filters the centre direction):

  current   the engine's curve
  all       w = 1: stabilize everything
  gain      per band, the gain of the fit segments (--per-axis: one per axis)
  family    floor + (1 − floor)·H(f; fc), H the engine's Gaussian low-pass with
            −3 dB at fc, floor and fc chosen on the fit segments
  oracle    per band, the gain of the evaluated segments themselves (the best
            any per-band weight could do; not available to the engine)

Residuals: band RMS of the x and y motion of the border features (px per frame
pair, as shake.py --border 0.25), their root sum over 1–12.5 Hz, and a
jitter-weighted root sum (|2 sin(πf/fps)|², the first difference of the motion
that shake.py's jitter measures). The model uses the engine's calibration.

  python weights.py [--per-axis]
"""
import argparse
import os
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import bands  # noqa: E402
import scan  # noqa: E402

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
FIT_DIR = os.path.join(REPO, "media", "fit")  # cached feature tracks (gitignored)
DUMP_DIR = os.path.join(REPO, "media", "dump")

FPS = bands.FPS
BANDS = [b for b in bands.BANDS if b[0] >= 1]
# Gyro calibration of crates/sony/src/model.rs (default_axes), per camera model
ENGINE = {"ZV-E1": {"gz": 0.9537, "ax": 0.008, "ay": 0.019, "az": 0.024}, "ILCE-7SM3": {"gy": 0.95}}
MODES = {
    "Dynamic Active (ZV-E1)": {
        "cutoff": 4.0,
        "fit": [("ZVE-1_20261011_4944.json", "300_300"), ("ZVE-1_20261011_4940.json", "4940_200_300")],
        "check": [("ZVE-1_20261011_4944.json", "0_299"), ("ZVE-1_20261011_4944.json", "600_275")],
    },
    "Active (A7S III)": {
        "cutoff": None,
        "fit": [("A7S320261011_5106.json", "5106_3000_300"), ("A7S320261011_5107.json", "5107_0_264")],
        "check": [("A7S320261011_5106.json", "5106_3300_300"), ("A7S320261011_5106.json", "5106_3750_300"),
                  ("A7S320261011_5107.json", "5107_264_263")],
    },
}
FLOORS = [0.0, 0.05, 0.1, 0.15, 0.2, 0.25, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.85, 0.9, 0.95, 1.0]
CUTOFFS = [2.0, 3.0, 3.5, 4.0, 4.5, 5.0, 6.0, 7.0, 8.0]

_spectra = {}


def spectra(dump, seg):
    """Frequencies and the measured and predicted x, y spectra of a segment (px per frame pair)."""
    if (dump, seg) not in _spectra:
        scan.DUMP = os.path.join(DUMP_DIR, dump)
        import calibrate  # its Model reads scan.DUMP

        model = calibrate.Model()
        clip = model.apply(dict(calibrate.P0, **ENGINE.get(model.clip.camera, {})))
        _, meas, pred = bands.motion_series(clip, scan.load_pairs(f"{FIT_DIR}/pairs_{seg}.npz"))
        f, M = bands.spectra(meas[:, :2])
        _, P = bands.spectra(pred[:, :2])
        _spectra[(dump, seg)] = (f, M, P)
    return _spectra[(dump, seg)]


def lowpass(f, cutoff):
    """Response of the engine's direction smoothing in fast_pointing (crates/core/src/path.rs)."""
    sigma = 0.1325 * FPS / cutoff
    r = int(np.ceil(3 * sigma))
    o = np.arange(-r, r + 1)
    k = np.exp(-0.5 * (o / sigma) ** 2)
    return np.cos(2 * np.pi * np.outer(f, o) / FPS) @ k / k.sum()


def family(floor, cutoff):
    return lambda f: floor + (1 - floor) * lowpass(f, cutoff)


def current(cutoff):
    """The engine's curve: the Gaussian of keep_above_hz, or w = 1 (floor 1) without a cutoff."""
    return family(0.0, cutoff) if cutoff else family(1.0, 4.0)


def gains(segs, per_axis=False):
    """Per band Re(S_mp)/S_pp pooled over segments: (bands, 2) per axis or x and y together."""
    g = np.zeros((len(BANDS), 2))
    for i, (a, b) in enumerate(BANDS):
        smp, spp = np.zeros(2), np.zeros(2)
        for s in segs:
            f, M, P = spectra(*s)
            k = (f >= a) & (f < b)
            smp += np.sum(M[k] * np.conj(P[k]), axis=0).real
            spp += np.sum(abs(P[k]) ** 2, axis=0)
        g[i] = smp / spp if per_axis else smp.sum() / spp.sum()
    return g


def stepwise(g, below):
    """Per band weights, `below` (the current curve) under the first band."""
    def w(f):
        out = np.repeat(below(f)[:, None], 2, axis=1)
        for i, (a, b) in enumerate(BANDS):
            out[(f >= a) & ((f < b) if i < len(BANDS) - 1 else (f <= b))] = g[i]
        return out
    return w


def residual(segs, curve):
    """Band power of M − w·P (bands, 2), pooled over segments, and the jitter-weighted power (2)."""
    pw, jit = np.zeros((len(BANDS), 2)), np.zeros(2)
    for s in segs:
        f, M, P = spectra(*s)
        w = curve(f)
        R = M - (w if w.ndim == 2 else w[:, None]) * P
        for i, (a, b) in enumerate(BANDS):
            pw[i] += np.sum(abs(R[(f >= a) & (f < b)]) ** 2, axis=0)
        k = (f >= BANDS[0][0]) & (f < BANDS[-1][1])
        jit += np.sum((2 * np.sin(np.pi * f[k] / FPS))[:, None] ** 2 * abs(R[k]) ** 2, axis=0)
    return pw, jit


def totals(r):
    pw, jit = r
    return np.sqrt(pw.sum()), np.sqrt(jit.sum())


def pick_family(segs):
    """(floor, cutoff) with the lowest jitter-weighted x + y residual on segs."""
    return min(((a, fc) for a in FLOORS for fc in CUTOFFS), key=lambda p: totals(residual(segs, family(*p)))[1])


def curves(mode, fit, check, per_axis):
    cur = current(mode["cutoff"])
    fam = pick_family(fit)
    return {
        "current": cur,
        "all": family(1.0, 4.0),
        "gain": stepwise(gains(fit, per_axis), cur),
        f"family {fam[0]:g}/{fam[1]:g} Hz": family(*fam),
        "oracle": stepwise(gains(check, per_axis), cur),
    }


def change(new, old):
    return f"{100 * (new / old - 1):+.0f}%"


def table(title, segs, cs):
    print(f"{title}: residual x+y RMS per band (px), root sum 1–12.5 Hz, jitter-weighted; change against current")
    print(f"  {'':<22}" + "".join(f"{f'{a:g}-{b:g}':>8}" for a, b in BANDS) + f"{'1-12.5':>8}{'jitter':>8}")
    base = totals(residual(segs, cs["current"]))
    for name, c in cs.items():
        r = residual(segs, c)
        t = totals(r)
        print(f"  {name:<22}" + "".join(f"{v:8.3f}" for v in np.sqrt(r[0].sum(axis=1))) + f"{t[0]:8.3f}{t[1]:8.3f}"
              + ("" if name == "current" else f"   {change(t[0], base[0])} / {change(t[1], base[1])}"))


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--per-axis", action="store_true", help="separate gain curves for x (yaw) and y (pitch)")
    args = ap.parse_args()
    for name, mode in MODES.items():
        fit, check = mode["fit"], mode["check"]
        print(f"===== {name}: fit {', '.join(s for _, s in fit)}; held out {', '.join(s for _, s in check)}")
        g = gains(fit, args.per_axis)
        for ax in range(g.shape[1] if args.per_axis else 1):
            label = ["x (yaw)", "y (pitch)"][ax] if args.per_axis else "x+y"
            print(f"  gain of the fit segments, {label}: " + "  ".join(f"{a:g}-{b:g}: {v:.2f}" for (a, b), v in zip(BANDS, g[:, ax])))
        print("  current weight at band centres: " + "  ".join(
            f"{0.5 * (a + b):g}: {v:.2f}" for (a, b), v in zip(BANDS, current(mode["cutoff"])(np.array([0.5 * (a + b) for a, b in BANDS])))))
        cs = curves(mode, fit, check, args.per_axis)
        for s in check:
            table(f"held out {s[1]}", [s], cs)
        table("held out, pooled", check, cs)
        # Leave one out: every segment of the mode evaluated with weights from all the others
        print("leave-one-out (weights from the other segments): root sum 1–12.5 Hz / jitter-weighted, against current")
        segs = fit + check
        pooled = {}
        for s in segs:
            rest = [x for x in segs if x != s]
            cs = curves(mode, rest, [s], args.per_axis)
            res = {k: residual([s], c) for k, c in cs.items()}
            fam = next(k for k in cs if k.startswith("family"))
            for k, r in res.items():
                key = "family" if k == fam else k
                p = pooled.setdefault(key, [np.zeros_like(r[0]), np.zeros_like(r[1])])
                p[0] += r[0]
                p[1] += r[1]
            base = totals(res["current"])
            print(f"  {s[1]:<14} " + "  ".join(
                f"{k} {change(totals(r)[0], base[0])}/{change(totals(r)[1], base[1])}" for k, r in res.items() if k not in ("current", "all")))
        base = totals(pooled["current"])
        print(f"  {'pooled':<14} " + "  ".join(
            f"{k} {change(totals(r)[0], base[0])}/{change(totals(r)[1], base[1])}" for k, r in pooled.items() if k not in ("current", "all")))
        print()


if __name__ == "__main__":
    main()
