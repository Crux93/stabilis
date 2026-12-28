# SPDX-License-Identifier: GPL-3.0-or-later
"""Stabilis: save which parts of each file are on the current timeline.

On the Edit and Color pages Resolve does not tell an effect the clip's in and
out points. This script records them in the file ranges.json (see ranges_path), and
the Stabilis effect then chooses its crop for those parts only, so a shaky start
of the recording that is not on the timeline does not enlarge the crop.

On macOS and Windows the Stabilis window (Workspace > Workflow Integrations >
Stabilis) keeps this file up to date by itself. Run this script after editing
when you do not want to keep it running, and on Linux, where Resolve has no
workflow integrations. Both need DaVinci Resolve Studio.

The format of the file and the rules are the same as in
resolve-integration/io.github.hocide.stabilis/ranges.js, where they are
described; resolve-integration/test/update-cases.json checks both.

The text of the scripts is plain ASCII: we could not check with which encoding
Resolve reads them on Windows.
"""

import json
import math
import os
import re
import subprocess
import sys
from datetime import datetime, timezone
from time import sleep

KEEP_SECONDS = 90 * 24 * 3600


def ranges_path(platform=sys.platform, env=os.environ, home=os.path.expanduser("~")):
    """The ranges file, in the same place as in ofx/shell/platform.h."""
    if platform == "win32":
        folder = [env["LOCALAPPDATA"]]
    elif platform == "darwin":
        folder = [home, "Library", "Application Support"]
    else:
        folder = [home, ".local", "share"]
    return os.path.join(*folder, "Stabilis", "ranges.json")


def folder_name(platform=sys.platform):
    """The folder of the ranges file, for a message to the user."""
    if platform == "win32":
        return "%LOCALAPPDATA%\\Stabilis"
    if platform == "darwin":
        return "Library > Application Support > Stabilis in your home folder"
    return ".local/share/Stabilis in your home folder"


def is_camera_file(path):
    """Only these files can hold the motion data that the effect needs."""
    return path.lower().endswith((".mp4", ".mxf"))


def merge(ranges):
    """Sorted, merged inclusive [first, last] ranges."""
    merged = []
    for first, last in sorted(ranges):
        if merged and first <= merged[-1][1] + 1:
            merged[-1][1] = max(merged[-1][1], last)
        else:
            merged.append([first, last])
    return merged


def frames_used(ranges):
    return sum(last - first + 1 for first, last in ranges)


def uses_most(ranges, frames):
    """True when merged ranges cover more than 3/4 of a file with this many frames."""
    # Frames past the end mean that the length is not the file's (a subclip): then it says nothing
    known = bool(ranges) and ranges[-1][1] < frames
    return known and frames_used(ranges) > 0.75 * frames


def union(timelines, frames, current_key):
    """The ranges of all timelines together.

    Another timeline with nearly the whole file (selects, synced recordings) is
    left out: it would widen every crop to the whole file. It counts while it is
    the current one, or the only one.
    """
    picked = [t for key, t in timelines.items() if key == current_key or not uses_most(t["ranges"], frames)]
    return merge([r for t in picked or timelines.values() for r in t["ranges"]])


def age(iso, now):
    """Seconds since an ISO time in UTC; infinity when it is missing or not a time."""
    try:
        time = datetime.strptime(str(iso)[:19], "%Y-%m-%dT%H:%M:%S")  # fromisoformat needs Python 3.7
    except ValueError:
        return math.inf
    return now - time.replace(tzinfo=timezone.utc).timestamp()


def update(files, current, now):
    """The new content of "files" after the current timeline was read.

    current: {"key", "timeline", "project", "files": {path: {"ranges", "frames"}}}, now: seconds.
    """
    time = datetime.fromtimestamp(now, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    result = {}
    for path in {**files, **current["files"]}:
        if not is_camera_file(path):
            continue
        old, used = files.get(path, {}), current["files"].get(path)
        if "timelines" not in old and used is None:
            # Written before there were timelines: keep it until the file is seen again
            if age(old.get("updated"), now) <= KEEP_SECONDS:
                result[path] = old
            continue
        timelines = {key: t for key, t in old.get("timelines", {}).items()
                     if key == current["key"] or age(t["seen"], now) <= KEEP_SECONDS}
        if used:
            # A new time means writing the file, so all files get one on the first look of a day only
            seen = timelines.get(current["key"], {}).get("seen", "")
            timelines[current["key"]] = {"ranges": used["ranges"], "timeline": current["timeline"],
                                         "project": current["project"],
                                         "seen": seen if seen[:10] == time[:10] else time}
        else:
            timelines.pop(current["key"], None)
        if not timelines:
            continue
        frames = max(old.get("frames", 0), used["frames"] if used else 0)
        result[path] = {"ranges": union(timelines, frames, current["key"]), "frames": frames, "timelines": timelines}
    return result


def read_timeline(timeline):
    """Reads a timeline: ({path: {"ranges", "frames"}}, number of nested clips).

    Nested are the compound clips, multicam clips and nested timelines, which
    have no file of their own and are not looked into.
    """
    files, nested = {}, 0
    for track in range(1, timeline.GetTrackCount("video") + 1):
        if timeline.GetIsTrackEnabled("video", track) is False:
            continue
        for item in timeline.GetItemListInTrack("video", track) or []:
            media = item.GetMediaPoolItem()
            if not media or item.GetClipEnabled() is False:
                continue
            path = media.GetClipProperty("File Path")
            if not path:
                kind = str(media.GetClipProperty("Type"))
                nested += bool(re.search("compound|multicam|timeline", kind, re.IGNORECASE))
                continue
            if not is_camera_file(path):
                continue
            start, end = item.GetSourceStartFrame(), item.GetSourceEndFrame()  # end is exclusive
            if start is None or end is None:
                continue
            first, last = math.floor(min(start, end)), math.ceil(max(start, end)) - 1
            if not 0 <= first <= last:
                continue
            if path not in files:
                frames = str(media.GetClipProperty("Frames"))
                files[path] = {"ranges": [], "frames": int(frames) if frames.isdigit() else 0}
            files[path]["ranges"].append([first, last])
    for used in files.values():
        used["ranges"] = merge(used["ranges"])
    return files, nested


def has_ranges(entry):
    return isinstance(entry, dict) and isinstance(entry.get("ranges"), list) and all(
        isinstance(r, list) and len(r) == 2 and all(type(n) is int for n in r) for r in entry["ranges"])


def is_valid(data):
    if not isinstance(data, dict) or not isinstance(data.get("files"), dict):
        return False
    for entry in data["files"].values():
        if not has_ranges(entry):
            return False
        timelines = entry.get("timelines", {})
        if not isinstance(timelines, dict):
            return False
        if not all(has_ranges(t) and isinstance(t.get("seen"), str) for t in timelines.values()):
            return False
    return True


def load(ranges_file):
    """Reads "files"; returns (files, damaged).

    A file that makes no sense or cannot be read is kept as ranges.bad.json, and damaged is True.
    """
    try:
        with open(ranges_file, encoding="utf-8") as f:
            data = json.load(f)
        if is_valid(data):
            return data["files"], False
    except FileNotFoundError:
        return {}, False
    except PermissionError:
        if sys.platform == "win32":
            raise  # in use, see save
    except (OSError, ValueError):
        pass
    os.replace(ranges_file, os.path.join(os.path.dirname(ranges_file), "ranges.bad.json"))
    return {}, True


def store(ranges_file, files):
    """Replaces the file in one step, so that the effect never reads half of it.

    It holds paths and project names, so only the user can read it.
    """
    os.makedirs(os.path.dirname(ranges_file), exist_ok=True)
    temp = f"{ranges_file}.{os.getpid()}.tmp"  # the integration may be writing at the same time
    try:
        with open(os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w", encoding="utf-8") as f:
            json.dump({"version": 1, "files": files}, f, indent=1, ensure_ascii=False)
        os.replace(temp, ranges_file)
    except OSError:
        if os.path.isfile(temp):
            os.remove(temp)
        raise


def save(ranges_file, current, now=None):
    """Brings the file up to date with the current timeline; returns (changed, damaged).

    It is written only when something in it changed, because every write makes the effect plan again.

    On Windows a file can be neither read nor replaced in a moment when another program has it
    open: the effect, the integration or a virus scanner. Then this tries again for a second, each
    time from reading the file on, because the integration may just have written something new.
    Elsewhere such an error does not pass by itself.
    """
    damaged = False  # stays True: after a failed write the next try no longer finds the damaged file
    for tries_left in reversed(range(10)):
        try:
            files, bad = load(ranges_file)
            damaged = damaged or bad
            updated = update(files, current, datetime.now().timestamp() if now is None else now)
            changed = json.dumps(updated) != json.dumps(files)
            if changed:
                store(ranges_file, updated)
            return changed, damaged
        except PermissionError:
            if not tries_left or sys.platform != "win32":
                raise
            sleep(0.1)


def count(n, what):
    return f"{n} {what}{'' if n == 1 else 's'}"


def run(resolve, ranges_file=ranges_path()):
    """Updates the file; returns the report: (summary lines, one line per file)."""
    project = resolve.GetProjectManager().GetCurrentProject()
    timeline = project.GetCurrentTimeline() if project else None
    if timeline is None:
        return ["No timeline is open. Open a timeline and run the script again."], []
    files, nested = read_timeline(timeline)
    current = {"key": f"{project.GetUniqueId()}/{timeline.GetUniqueId()}", "timeline": timeline.GetName(),
               "project": project.GetName(), "files": files}
    try:
        changed, damaged = save(ranges_file, current)
    except OSError as e:
        return ["Could not save the ranges file. Check that the disk is not full and that you may write to the "
                f"folder {folder_name()}. ({e})"], []
    if files:
        done = "Saved" if changed else "Already up to date"
        summary = [f"{done}: {count(len(files), 'file')} on the timeline \"{timeline.GetName()}\"."]
    else:
        summary = [f"There are no .mp4 or .mxf clips on the timeline \"{timeline.GetName()}\"."]
    if nested:
        what = ("1 clip is a compound clip, a multicam clip or a nested timeline." if nested == 1
                else f"{nested} clips are compound clips, multicam clips or nested timelines.")
        summary.append(f"{what} Stabilis does not look inside: there the crop is usually chosen for the whole file.")
    if damaged:
        summary.append("The old ranges file was damaged. It was kept as ranges.bad.json and a new one was started.")
    lines = []
    for path, used in sorted(files.items()):
        of = f" of {used['frames']}" if used["frames"] else ""
        lines.append(f"{os.path.basename(path)}: {count(len(used['ranges']), 'piece')}, "
                     f"{frames_used(used['ranges'])}{of} frames used")
    return summary, lines


# The report window; the same code is in "Stabilis - Stabilize Selected.py", because
# every file in this folder is an entry of the Scripts menu.


def show_window(text):
    """A window of Resolve's own toolkit."""
    ui = fusion.UIManager  # noqa: F821 (globals of Resolve's script menu)
    dispatcher = bmd.UIDispatcher(ui)  # noqa: F821
    window = dispatcher.AddWindow(
        {"ID": "StabilisRanges", "WindowTitle": "Stabilis", "Geometry": [400, 300, 560, 280]},
        ui.VGroup(
            [
                ui.TextEdit({"ID": "Report", "ReadOnly": True, "PlainText": text}),
                ui.HGroup({"Weight": 0}, [ui.HGap(0, 1), ui.Button({"ID": "OK", "Text": "OK"})]),
            ]
        ),
    )

    def close(event):
        dispatcher.ExitLoop()

    window.On.OK.Clicked = close
    window.On.StabilisRanges.Close = close
    window.Show()
    dispatcher.RunLoop()
    window.Hide()


def show_dialog(text, platform=sys.platform):
    """A plain message window of the system; the text goes in as an argument, so nothing in it can be run."""
    if platform == "win32":
        import ctypes  # not needed elsewhere

        ctypes.windll.user32.MessageBoxW(None, text, "Stabilis", 0x10040)  # MB_SETFOREGROUND, MB_ICONINFORMATION
        return
    if platform == "darwin":
        dialog = 'display dialog (item 1 of argv) with title "Stabilis" buttons {"OK"} default button 1'
        command = ["/usr/bin/osascript", "-e", f"on run argv\n{dialog}\nend run", "--", text]
    else:
        command = ["zenity", "--info", "--no-markup", "--title=Stabilis", f"--text={text}"]
    try:
        subprocess.run(command, check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except FileNotFoundError:
        pass  # a Linux desktop without zenity: the report is in the Console


def log(text):
    """Prints to the Console, with "?" for letters that its encoding does not have."""
    try:
        print(text)
    except UnicodeEncodeError:
        print(text.encode("ascii", "replace").decode("ascii"))


def show(resolve, summary, lines):
    """Prints the whole report to the Console and shows it in a window."""
    log("\n".join(["Stabilis", *summary, *lines]))
    try:
        # Resolve's window toolkit works only in Studio; elsewhere it opens a "requires Studio" prompt
        if "Studio" in resolve.GetProductName():
            show_window("\n".join([*summary, "", *lines]).strip())
            return
    except Exception as e:  # the report must still be seen
        log(f"Stabilis: no window ({e})")
    short = lines[:10]  # the dialog does not scroll
    if len(lines) > len(short):
        short.append(f"... and {len(lines) - len(short)} more. The full list is in Workspace > Console.")
    show_dialog("\n".join([*summary, "", *short]).strip())


if __name__ == "__main__":
    show(resolve, *run(resolve))  # noqa: F821 (global of Resolve's script menu)
