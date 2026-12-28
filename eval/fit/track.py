# SPDX-License-Identifier: GPL-3.0-or-later
"""Track feature pairs on a clip segment and cache them for the fit scripts.

  python track.py CLIP START COUNT NAME   → media/fit/pairs_NAME.npz
"""
import os
import sys

import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from fidelity import track_pairs  # noqa: E402

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
FIT_DIR = os.path.join(REPO, "media", "fit")

if __name__ == "__main__":
    clip, start, count, name = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
    os.makedirs(FIT_DIR, exist_ok=True)
    pairs = track_pairs(clip, start, count)
    np.savez(f"{FIT_DIR}/pairs_{name}.npz", pairs=np.array(pairs, dtype=object))
    print(f"{len(pairs)} pairs → {FIT_DIR}/pairs_{name}.npz")
