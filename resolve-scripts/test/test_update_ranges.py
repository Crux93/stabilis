# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests of the menu scripts: python3 resolve-scripts/test/test_update_ranges.py

They are outside the Edit folder, whose files are entries of Resolve's Scripts menu.
"""

import contextlib
import ctypes
import importlib.util
import io
import json
import os
import stat
import sys
import tempfile
import threading
import unittest
from datetime import datetime, timezone
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
CASES = os.path.join(HERE, "..", "..", "resolve-integration", "test", "update-cases.json")

sys.dont_write_bytecode = True  # no __pycache__ in the folder of the scripts


def script(name):
    path = os.path.join(HERE, "..", "Edit", name + ".py")
    spec = importlib.util.spec_from_file_location(name.replace(" ", "_"), path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


ranges = script("Stabilis - Update Ranges")
selected = script("Stabilis - Stabilize Selected")

with open(CASES, encoding="utf-8") as f:
    FIXTURE = json.load(f)
NOW = datetime.strptime(FIXTURE["now"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc).timestamp()


class Returns:
    """An object of Resolve's API: every keyword is a method, a function is called with the arguments."""

    def __init__(self, **methods):
        for name, value in methods.items():
            setattr(self, name, value if callable(value) else lambda *_, value=value: value)


def clip(path="", kind=None, frames="1000", source=(0, 10), enabled=True):
    """A timeline item; without a kind it has no media pool item (a title, an Adjustment Clip)."""
    properties = {"File Path": path, "Type": kind, "Frames": frames}
    return Returns(GetMediaPoolItem=Returns(GetClipProperty=properties.get) if kind else None,
                   GetClipEnabled=enabled, GetSourceStartFrame=source[0], GetSourceEndFrame=source[1])


def timeline(*tracks, disabled=()):
    return Returns(GetTrackCount=len(tracks), GetIsTrackEnabled=lambda _, track: track not in disabled,
                   GetItemListInTrack=lambda _, track: tracks[track - 1], GetUniqueId="t1", GetName="Edit")


def resolve(current, product="DaVinci Resolve Studio"):
    project = Returns(GetCurrentTimeline=current, GetUniqueId="p1", GetName="Film")
    return Returns(GetProjectManager=Returns(GetCurrentProject=project), GetProductName=product)


class SystemTest(unittest.TestCase):
    def test_the_ranges_file_of_each_system(self):
        env, home = {"LOCALAPPDATA": os.path.join("Users", "Ola", "AppData", "Local")}, os.path.join("home", "ola")
        for platform, folder in [("win32", [env["LOCALAPPDATA"]]),
                                 ("darwin", [home, "Library", "Application Support"]),
                                 ("linux", [home, ".local", "share"])]:
            with self.subTest(platform):
                self.assertEqual(ranges.ranges_path(platform, env, home),
                                 os.path.join(*folder, "Stabilis", "ranges.json"))
        self.assertEqual(ranges.folder_name("win32"), "%LOCALAPPDATA%\\Stabilis")
        self.assertIn("Application Support", ranges.folder_name("darwin"))
        self.assertIn(".local/share", ranges.folder_name("linux"))

    def test_the_scripts_are_plain_ascii(self):
        for module in (ranges, selected):
            with open(module.__file__, "rb") as f:
                f.read().decode("ascii")


class UpdateTest(unittest.TestCase):
    def test_cases_shared_with_the_integration(self):
        for case in FIXTURE["cases"]:
            with self.subTest(case["name"]):
                updated = ranges.update(case["files"], case["current"], NOW)
                self.assertEqual(json.dumps(updated, indent=1), json.dumps(case["expected"], indent=1))
                self.assertEqual(json.dumps(ranges.update(updated, case["current"], NOW)), json.dumps(updated))


class ReadTimelineTest(unittest.TestCase):
    def test_merges_the_pieces_of_a_file(self):
        files, nested = ranges.read_timeline(timeline(
            [clip("/v/C1.MP4", "Video + Audio", source=(300, 600)), clip("/v/C2.mxf", "Video")],
            [clip("/v/C1.MP4", "Video + Audio", source=(650, 590))]))
        self.assertEqual(files, {"/v/C1.MP4": {"ranges": [[300, 649]], "frames": 1000},
                                 "/v/C2.mxf": {"ranges": [[0, 9]], "frames": 1000}})
        self.assertEqual(nested, 0)

    def test_skips_what_is_not_rendered_and_counts_nested_clips(self):
        files, nested = ranges.read_timeline(timeline(
            [clip("/v/C1.MP4", "Video"), clip(kind="Compound")],
            [clip("/v/C2.MP4", "Video", enabled=False), clip(kind="Compound", enabled=False),
             clip("/v/music video.mov", "Video"), clip("/v/C3.MP4", "Video", source=(5, 5)),
             clip("/v/C4.MP4", "Video", source=(None, None)),
             clip(kind="Compound"), clip(kind="Multicam"), clip(kind="Timeline"), clip(kind="Generator"), clip(),
             clip("/v/C5.MP4", "Video", frames="", source=(5.0, 6.0))], disabled=(1,)))
        self.assertEqual(json.dumps(files), '{"/v/C5.MP4": {"ranges": [[5, 5]], "frames": 0}}')
        self.assertEqual(nested, 3)


def on_system(platform):
    """Only on Windows can a file be in use by another program."""
    return mock.patch.object(ranges.sys, "platform", platform)


class FileTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.file = os.path.join(folder.name, "Stabilis", "ranges.json")

    def test_writes_only_when_something_changed(self):
        on = resolve(timeline([clip("/v/Zażółć/C1.MP4", "Video", source=(300, 600))]))
        summary, lines = ranges.run(on, self.file)
        self.assertEqual(summary, ['Saved: 1 file on the timeline "Edit".'])
        self.assertEqual(lines, ["C1.MP4: 1 piece, 300 of 1000 frames used"])
        if os.name == "posix":
            self.assertEqual(stat.S_IMODE(os.stat(self.file).st_mode), 0o600)
        self.assertEqual(os.listdir(os.path.dirname(self.file)), ["ranges.json"])
        written = os.stat(self.file).st_mtime_ns
        self.assertEqual(ranges.run(on, self.file)[0], ['Already up to date: 1 file on the timeline "Edit".'])
        self.assertEqual(os.stat(self.file).st_mtime_ns, written)
        with open(self.file, encoding="utf-8") as f:
            data = json.load(f)
        self.assertEqual(data["version"], 1)
        self.assertEqual(data["files"]["/v/Zażółć/C1.MP4"]["ranges"], [[300, 599]])
        self.assertEqual(list(data["files"]["/v/Zażółć/C1.MP4"]["timelines"]), ["p1/t1"])

    def test_keeps_a_damaged_file(self):
        on = resolve(timeline([clip("/v/C1.MP4", "Video"), clip(kind="Multicam")]))
        os.makedirs(os.path.dirname(self.file))
        for text in ['{"version": 1, "files": {"/v/C1', "[]", '{"files": {"/v/C1.MP4": {"ranges": [[1]]}}}']:
            with self.subTest(text):
                with open(self.file, "w") as f:
                    f.write(text)
                summary, _ = ranges.run(on, self.file)
                self.assertEqual(len(summary), 3)
                self.assertIn("a multicam clip", summary[1])
                self.assertIn("ranges.bad.json", summary[2])
                with open(os.path.join(os.path.dirname(self.file), "ranges.bad.json")) as f:
                    self.assertEqual(f.read(), text)
                self.assertEqual(list(ranges.load(self.file)[0]), ["/v/C1.MP4"])

    def test_waits_for_a_program_that_reads_the_file(self):
        ranges.run(resolve(timeline([clip("/v/C1.MP4", "Video")])), self.file)
        reader = open(self.file, encoding="utf-8")  # on Windows it cannot be replaced until this is closed
        timer = threading.Timer(0.3, reader.close)
        timer.start()
        summary, _ = ranges.run(resolve(timeline([clip("/v/C2.MP4", "Video")])), self.file)
        timer.join()
        self.assertEqual(summary, ['Saved: 1 file on the timeline "Edit".'])
        self.assertEqual(list(ranges.load(self.file)[0]), ["/v/C2.MP4"])

    def test_a_locked_file_is_tried_again_from_the_start(self):
        def current(key, path):
            return {"key": key, "timeline": "Edit", "project": "Film",
                    "files": {path: {"ranges": [[0, 9]], "frames": 1000}}}

        def locked_once(source, target):
            """The integration has the file open and changes it before the script tries again."""
            patch.stop()
            ranges.save(self.file, current("p1/t2", "/v/C2.MP4"), NOW)
            raise PermissionError(13, "in use")

        patch = mock.patch.object(ranges.os, "replace", locked_once)
        patch.start()
        with on_system("win32"), mock.patch.object(ranges, "sleep") as sleep:
            self.assertEqual(ranges.save(self.file, current("p1/t1", "/v/C1.MP4"), NOW), (True, False))
            self.assertEqual(sleep.call_count, 1)
        self.assertEqual(sorted(ranges.load(self.file)[0]), ["/v/C1.MP4", "/v/C2.MP4"])  # neither writer lost its part

    def test_a_file_that_stays_locked_is_left_as_it_is(self):
        ranges.run(resolve(timeline([clip("/v/C1.MP4", "Video")])), self.file)
        on = resolve(timeline([clip("/v/C2.MP4", "Video")]))
        locked = mock.Mock(side_effect=PermissionError(13, "in use"))
        for name, target in [("replace", ranges.os), ("open", ranges)]:  # it cannot be written, or not even read
            with self.subTest(name), on_system("win32"), mock.patch.object(ranges, "sleep"), \
                    mock.patch.object(target, name, locked, create=True):
                self.assertIn("Could not save", ranges.run(on, self.file)[0][0])
            self.assertEqual(os.listdir(os.path.dirname(self.file)), ["ranges.json"])
            self.assertEqual(list(ranges.load(self.file)[0]), ["/v/C1.MP4"])

    def test_a_damaged_file_is_reported_even_when_the_new_one_cannot_be_written_at_once(self):
        os.makedirs(os.path.dirname(self.file))
        with open(self.file, "w") as f:
            f.write("damaged")
        real, refused = os.replace, []

        def refuse_first(source, target):
            if target == self.file and not refused:
                refused.append(target)
                raise PermissionError(13, "in use")
            real(source, target)

        with on_system("win32"), mock.patch.object(ranges, "sleep"), \
                mock.patch.object(ranges.os, "replace", refuse_first):
            summary, _ = ranges.run(resolve(timeline([clip("/v/C1.MP4", "Video")])), self.file)
        self.assertEqual(refused, [self.file])
        self.assertIn("ranges.bad.json", summary[1])

    def test_a_file_that_the_user_may_not_read_is_set_aside_except_on_windows(self):
        ranges.run(resolve(timeline([clip("/v/C1.MP4", "Video")])), self.file)
        real, refused = open, []

        def refuse_first(file, *args, **kwargs):
            if not refused:
                refused.append(file)
                raise PermissionError(13, "Permission denied")
            return real(file, *args, **kwargs)

        with on_system("linux"), mock.patch.object(ranges, "open", refuse_first, create=True):
            summary, _ = ranges.run(resolve(timeline([clip("/v/C2.MP4", "Video")])), self.file)
        self.assertEqual(refused, [self.file])
        self.assertIn("ranges.bad.json", summary[1])
        self.assertEqual(sorted(os.listdir(os.path.dirname(self.file))), ["ranges.bad.json", "ranges.json"])
        self.assertEqual(list(ranges.load(self.file)[0]), ["/v/C2.MP4"])

    def test_explains_what_went_wrong(self):
        self.assertIn("No timeline is open", ranges.run(resolve(None), self.file)[0][0])
        with open(os.path.dirname(self.file), "w"):  # a file where the folder should be
            pass
        self.assertIn("Could not save", ranges.run(resolve(timeline([clip("/v/C1.MP4", "Video")])), self.file)[0][0])


class ShowTest(unittest.TestCase):
    """Both scripts show their report the same way."""

    def report(self, module, product, lines, **patches):
        """Returns (printed text, text in Resolve's window, text in the system's dialog)."""
        window, dialog = mock.Mock(**patches), mock.Mock()
        printed = io.StringIO()
        with mock.patch.object(module, "show_window", window), mock.patch.object(module, "show_dialog", dialog), \
                contextlib.redirect_stdout(printed):
            module.show(Returns(GetProductName=product), ["Summary."], lines)
        return (printed.getvalue(), *(m.call_args[0][0] if m.called else None for m in (window, dialog)))

    def test_window_in_studio_and_dialog_elsewhere(self):
        lines = [f"C{n}.MP4" for n in range(12)]
        for module in (ranges, selected):
            with self.subTest(module.__name__):
                printed, window, dialog = self.report(module, "DaVinci Resolve Studio", lines)
                self.assertIn("C11.MP4", printed)
                self.assertIn("C11.MP4", window)
                self.assertIsNone(dialog)
                printed, window, dialog = self.report(module, "DaVinci Resolve", lines)
                self.assertIn("C11.MP4", printed)
                self.assertIsNone(window)
                self.assertIn("C9.MP4\n... and 2 more.", dialog)
                self.assertNotIn("C10.MP4", dialog)
                _, _, dialog = self.report(module, "DaVinci Resolve Studio", lines, side_effect=NameError("fusion"))
                self.assertIn("Summary.", dialog)

    def test_the_dialog_of_each_system(self):
        text = 'Summary.\n"C1.MP4" & <b>'
        for module in (ranges, selected):
            with self.subTest(module.__name__):
                with mock.patch.object(module.subprocess, "run") as run:
                    module.show_dialog(text, "darwin")
                    self.assertEqual((run.call_args[0][0][0], run.call_args[0][0][-1]), ("/usr/bin/osascript", text))
                    module.show_dialog(text, "linux")
                    self.assertEqual((run.call_args[0][0][0], run.call_args[0][0][-1]), ("zenity", "--text=" + text))
                    run.side_effect = FileNotFoundError
                    module.show_dialog(text, "linux")  # no zenity: only the Console
                    run.reset_mock()
                    with mock.patch.object(ctypes, "windll", create=True) as windll:
                        module.show_dialog(text, "win32")
                    self.assertEqual(windll.user32.MessageBoxW.call_args[0][1], text)
                    run.assert_not_called()

    def test_a_console_without_unicode(self):
        for module in (ranges, selected):
            with self.subTest(module.__name__):
                console = io.TextIOWrapper(io.BytesIO(), encoding="ascii")
                with contextlib.redirect_stdout(console):
                    module.log("Zażółć.MP4: 1 piece")
                console.flush()
                self.assertEqual(console.buffer.getvalue().decode("ascii").strip(), "Za????.MP4: 1 piece")


class StabilizeSelectedTest(unittest.TestCase):
    """Only the report: building the Fusion composition needs Resolve."""

    def run_on(self, *items):
        return selected.run(resolve(Returns(GetSelectedClips=list(items))))

    def test_reports_every_selected_video_clip(self):
        def item(name, track="video", kind="video"):
            return Returns(GetName=name, GetTrackTypeAndIndex=[track, 1], GetType=kind, GetMediaPoolItem=None)

        self.assertIn("No video clip is selected", self.run_on(item("Sound", "audio", "audio"))[0][0])
        with mock.patch.object(selected, "stabilize", side_effect=["stabilized", "skipped: why", RuntimeError("no")]):
            summary, lines = self.run_on(item("A"), item("Dissolve", kind="transition"), item("B"), item("C"))
        self.assertEqual(summary, ["3 clips selected: 1 stabilized, 1 skipped, 1 error."])
        self.assertEqual(lines, ["A: stabilized", "B: skipped: why", "C: error: no"])


if __name__ == "__main__":
    unittest.main()
