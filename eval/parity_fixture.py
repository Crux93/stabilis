# SPDX-License-Identifier: GPL-3.0-or-later
"""Parity fixture for crates/sony/tests/parity.rs: world rays and next-frame
points of a 5×4 grid of recorded pixels from the reference model
(sony_model.py), with the uncalibrated axes diag(−1, −1, 1), a 0.3 ms time
offset and Sony's lens curve only where the camera did not correct distortion.

  python parity_fixture.py DUMP.json CLIP.MP4 FRAME [FRAME ...] > FIXTURE.json
"""

import json
import sys

import numpy as np

from sony_model import SonyClip


def main() -> int:
    dump, clip_name, frames = sys.argv[1], sys.argv[2], [int(f) for f in sys.argv[3:]]
    clip = SonyClip(dump, axes=np.diag([-1.0, -1.0, 1.0]))
    clip.use["lens"] = clip.frames[0].get("distortion_comp") is not True
    clip.time_offset_ms = 0.3
    xs, ys = np.linspace(40.0, 3800.0, 5), np.linspace(30.0, 2130.0, 4)
    points = np.array([(x, y) for y in ys for x in xs])
    cases = []
    for n in frames:
        rays = clip.recorded_to_world(n, points)
        nxt = clip.world_to_recorded(n + 1, rays)
        cases.append({"frame": n, "points": points.tolist(), "rays": rays.tolist(), "next_frame_points": nxt.tolist()})
    json.dump({"clip": clip_name, "time_offset_ms": clip.time_offset_ms, "cases": cases}, sys.stdout)
    return 0


if __name__ == "__main__":
    sys.exit(main())
