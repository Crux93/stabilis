# SPDX-License-Identifier: GPL-3.0-or-later
"""Summarize the Resolve probe log (~/Library/Logs/Stabilis/probe.jsonl).

One block per test case (the probe's Tag field): what page and render path
Resolve used, which source file it reported, the image it handed over, and how
the OFX time and Resolve's SrcFrame relate to the frame index decoded from the
test clip's barcode.
"""

import argparse
import collections
import json
import sys
from pathlib import Path

DEFAULT_LOG = Path.home() / "Library/Logs/Stabilis/probe.jsonl"


def scalar(v):
    """Probe values are a scalar, null, or a list when the host reports several."""
    if isinstance(v, list):
        values = [x for x in v if x is not None]
        return values[0] if len(values) == 1 else (values or None)
    return v


def histogram(values, limit=5):
    counts = collections.Counter(values).most_common(limit)
    return ", ".join(f"{k}: {n}" for k, n in counts)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("log", nargs="?", type=Path, default=DEFAULT_LOG)
    parser.add_argument("--pid", type=int, help="only this Resolve process (default: the latest one)")
    parser.add_argument("--all", action="store_true", help="all processes")
    args = parser.parse_args()

    events = [json.loads(line) for line in args.log.read_text().splitlines() if line.strip()]
    if not events:
        print("empty log")
        return 1
    pid = args.pid or events[-1]["pid"]
    if not args.all:
        events = [e for e in events if e["pid"] == pid]
    print(f"{args.log}: {len(events)} events" + ("" if args.all else f" from pid {pid}"))
    print("actions:", histogram((e["action"] for e in events), 20))

    for e in events:
        if e["action"] == "CreateInstance":
            inst = e.get("instance", {})
            print(
                f"create {e['plugin'].rsplit('.', 1)[-1]}: page={e.get('page')!r} in_args={e.get('in_args')} "
                f"page_status={e.get('page_status')} context={scalar(inst.get('OfxImageEffectPropContext'))} "
                f"src_path={scalar(inst.get('OfxImageEffectPropSrcFilePath'))!r} "
                f"fps={scalar(inst.get('OfxImageEffectPropFrameRate'))} "
                f"duration={scalar(inst.get('OfxImageEffectInstancePropEffectDuration'))}"
            )

    cases = collections.defaultdict(list)
    for e in events:
        if e["action"] == "Render":
            cases[(e.get("tag") or "(no tag)", e["plugin"].rsplit(".", 1)[-1])].append(e)

    for (tag, plugin), renders in sorted(cases.items()):
        first = renders[0]
        inp, src = first.get("in", {}), first.get("src_image", {})
        print(f"\n== {tag} [{plugin}] — {len(renders)} renders")
        print(f"  page: {sorted({r.get('page') for r in renders})}  path: {sorted({str(r.get('path')) for r in renders})}")
        print(f"  src_path: {sorted({str(scalar(r.get('src_path'))) for r in renders})}")
        print(
            f"  render scale {inp.get('OfxImageEffectPropRenderScale')}, window {inp.get('OfxImageEffectPropRenderWindow')}, "
            f"src bounds {src.get('OfxImagePropBounds')}, metal {scalar(inp.get('OfxImageEffectPropMetalEnabled'))}"
        )
        rows = []
        for r in renders:
            b = r.get("barcode") or {}
            rows.append((scalar(r["in"].get("OfxPropTime")), r.get("src_frame"), b.get("index") if b.get("ok") else None,
                         b.get("corners")))
        rows.sort(key=lambda x: (x[0] is None, x[0]))
        times = [t for t, *_ in rows if t is not None]
        print(f"  time {min(times) if times else None} … {max(times) if times else None}")
        print(f"  src_frame present: {sum(r[1] is not None for r in rows)}/{len(rows)}")
        decoded = [r for r in rows if r[2] is not None]
        print(f"  barcode decoded: {len(decoded)}/{len(rows)}, corners: {histogram(r[3] for r in rows)}")
        if decoded:
            print(f"  decoded − time: {histogram(r[2] - r[0] for r in decoded)}")
            with_src = [r for r in decoded if r[1] is not None]
            if with_src:
                print(f"  decoded − src_frame: {histogram(r[2] - r[1] for r in with_src)}")
        for row in rows[:3] + rows[-2:]:
            print(f"    time={row[0]} src_frame={row[1]} decoded={row[2]} corners={row[3]}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
