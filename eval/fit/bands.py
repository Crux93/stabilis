# SPDX-License-Identifier: GPL-3.0-or-later
"""Per-band agreement of the model's predicted image motion with the measured
motion, on the left/right border features (as eval/shake.py --border 0.25).

For every frame pair the measured motion (tracked features) and the predicted
motion (camera model) are reduced to a similarity (tx, ty at the frame centre,
roll). Per frequency band of these series:

  gain       Re(S_mp) / S_pp: how much of the predicted motion is in the picture
  coherence  |S_mp|² / (S_mm · S_pp)
  resid/meas RMS of (measured − predicted) over RMS of measured: stabilizing the
             band leaves the residual, leaving it alone leaves the measured
             motion, so stabilizing helps only below 1 (PathParams::keep_above_hz)

Spectra are Hann-windowed per segment and pooled over segments and the bins of
a band. With --components, the band RMS of every model component (as
components.py) for the first segment's clip.

  python bands.py DUMP.json SEGMENT [SEGMENT ...] [--params P.json] [--components]
"""
import argparse
import json
import os
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import scan  # noqa: E402

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
FIT_DIR = os.path.join(REPO, "media", "fit")  # cached feature tracks (gitignored)

FPS = 25.0
BANDS = [(0.15, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (6, 8), (8, 10), (10, 12.5)]
AXES = [(0, "x (yaw)", "px"), (1, "y (pitch)", "px"), (2, "roll", "mdeg")]


def border(q0):
    return (q0[:, 0] < 960) | (q0[:, 0] > 2880)


def motion_series(clip, pairs, use=None):
    """Per frame pair: measured and predicted similarity (tx, ty, roll) of the border features."""
    saved = dict(clip.use)
    if use:
        clip.use.update(use)
    clip.reset_orientation()
    keys, meas, pred = [], [], []
    for n in sorted(pairs):
        q0, q1 = pairs[n]
        m = border(q0)
        if n + 1 >= len(clip.frames) or m.sum() < 30:
            continue
        q0, q1 = q0[m], q1[m]
        p = clip.world_to_recorded(n + 1, clip.recorded_to_world(n, q0))
        keys.append(n)
        meas.append(scan.similarity(q1 - q0, q0)[:3])
        pred.append(scan.similarity(p - q0, q0)[:3])
    clip.use.clear()
    clip.use.update(saved)
    clip.reset_orientation()
    return np.array(keys), np.array(meas), np.array(pred)


def scaled(s):
    """Roll in millidegrees, so all columns read in similar magnitudes."""
    s = np.array(s, float)
    s[:, 2] = np.degrees(s[:, 2]) * 1000.0
    return s


def spectra(x):
    """Hann-windowed one-sided spectrum and its frequencies; Σ|X|² over a band is the band's variance."""
    w = np.hanning(len(x))
    X = np.fft.rfft((x - x.mean()) * w[:, None], axis=0) * np.sqrt(2.0 / (len(x) * np.sum(w**2)))
    return np.fft.rfftfreq(len(x), 1.0 / FPS), X


def band_stats(segments):
    """segments: list of (meas, pred) arrays (pairs, 3). Pooled per band and axis."""
    rows = []
    for a, b in BANDS:
        smm = np.zeros(3)
        spp = np.zeros(3)
        srr = np.zeros(3)
        smp = np.zeros(3, complex)
        for meas, pred in segments:
            f, M = spectra(meas)
            _, P = spectra(pred)
            k = (f >= a) & (f < b)
            smm += np.sum(abs(M[k]) ** 2, axis=0)
            spp += np.sum(abs(P[k]) ** 2, axis=0)
            srr += np.sum(abs(M[k] - P[k]) ** 2, axis=0)
            smp += np.sum(M[k] * np.conj(P[k]), axis=0)
        with np.errstate(invalid="ignore", divide="ignore"):
            rows.append({
                "band": (a, b),
                "meas": np.sqrt(smm),
                "pred": np.sqrt(spp),
                "resid": np.sqrt(srr),
                "gain": smp.real / spp,
                "coh": abs(smp) ** 2 / (smm * spp),
                "ratio": np.sqrt(srr / smm),
            })
    return rows


def print_table(rows, title):
    print(title)
    for ax, name, unit in AXES:
        print(f"  {name} [{unit}]   band      meas    pred   resid   gain    coh  resid/meas")
        for r in rows:
            a, b = r["band"]
            flag = "  keep" if r["ratio"][ax] > 1.0 else ""
            print(f"  {'':{len(name) + len(unit) + 3}}  {a:4.2g}-{b:<4.3g} {r['meas'][ax]:7.3f} {r['pred'][ax]:7.3f} {r['resid'][ax]:7.3f}"
                  f" {r['gain'][ax]:6.2f} {r['coh'][ax]:6.2f} {r['ratio'][ax]:8.2f}{flag}")
    print()


def components(clip, pairs):
    """Band RMS of every model component: full prediction minus the prediction without it."""
    _, meas, full = motion_series(clip, pairs)
    parts = {}
    for part in ["ibis", "window", "mesh", "bands", "rs"]:
        parts[part] = full - motion_series(clip, pairs, {part: False})[2]
    parts["gyro(+rs)"] = motion_series(clip, pairs, {"ibis": False, "window": False, "mesh": False, "bands": False})[2]
    series = [("measured", meas), ("predicted", full), ("residual", meas - full)] + list(parts.items())
    print("components (band RMS)")
    for ax, name, unit in AXES:
        print(f"  {name} [{unit}]  " + "".join(f"{a:>5.3g}-{b:<5.3g}" for a, b in BANDS))
        for label, s in series:
            f, X = spectra(scaled(s))
            print(f"    {label:<11}" + "".join(f"{np.sqrt(np.sum(abs(X[(f >= a) & (f < b), ax]) ** 2)):11.3f}" for a, b in BANDS))
    print()


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("dump")
    ap.add_argument("segments", nargs="+", help="names of media/fit/pairs_NAME.npz")
    ap.add_argument("--params", help="calibrate.py parameters (JSON); default P0")
    ap.add_argument("--components", action="store_true")
    ap.add_argument("--json", help="write the pooled table here")
    args = ap.parse_args()

    scan.DUMP = args.dump
    import calibrate  # after DUMP is set: its Model reads scan.DUMP

    params = dict(calibrate.P0, **json.load(open(args.params))) if args.params else dict(calibrate.P0)
    clip = calibrate.Model().apply(params)
    pooled = []
    for seg in args.segments:
        pairs = scan.load_pairs(f"{FIT_DIR}/pairs_{seg}.npz")
        _, meas, pred = motion_series(clip, pairs)
        pooled.append((scaled(meas), scaled(pred)))
        if len(args.segments) > 1:
            print_table(band_stats(pooled[-1:]), f"segment {seg} ({len(meas)} pairs)")
    rows = band_stats(pooled)
    print_table(rows, f"pooled: {', '.join(args.segments)}")
    if args.components:
        components(clip, scan.load_pairs(f"{FIT_DIR}/pairs_{args.segments[0]}.npz"))
    if args.json:
        out = [{k: (list(v) if k == "band" else np.asarray(v).tolist()) for k, v in r.items()} for r in rows]
        json.dump({"segments": args.segments, "params": params, "bands": out}, open(args.json, "w"), indent=1)


if __name__ == "__main__":
    main()
