# SPDX-License-Identifier: GPL-3.0-or-later
"""Stabilis: stabilize the clips selected on the timeline.

For every selected video clip the script builds a Fusion composition
MediaIn -> Stabilis -> MediaOut. The plugin's crop range is linked by
expressions to the clip's in and out points, so the crop and framing are
chosen for the part of the file that is on the timeline.

Running it again is safe: clips that already have Stabilis only get their links
refreshed. A clip whose Fusion composition holds other tools is left alone (add
Stabilis there by hand, right after MediaIn).

Run it from Workspace > Scripts on the Edit page. Menu scripts need DaVinci
Resolve Studio.
"""

import subprocess
import sys

PLUGIN_ID = "ofx.io.github.hocide.stabilis"
# File frames of the clip's first and last frame: the composition's render
# range is in clip time and MediaIn's GlobalIn is where file frame 0 sits.
RANGE_START = "comp.RenderStart - {media_in}.GlobalIn"
RANGE_END = "comp.RenderEnd - {media_in}.GlobalIn"


def reg_id(tool):
    return tool.GetAttrs()["TOOLS_RegID"]


def tools_of(comp):
    """Tools of a composition, without the audio meters Resolve adds on its own."""
    tools = (comp.GetToolList(False) or {}).values()
    return [t for t in tools if reg_id(t) != "AudioDisplay"]


def upstream(tool, input_name):
    """The tool connected to an input, or None."""
    connected = getattr(tool, input_name).GetConnectedOutput()
    return connected.GetTool() if connected else None


def link(tool, media_in):
    """Links the crop range to the clip's in/out and clears the manual frame offset."""
    name = media_in.GetAttrs()["TOOLS_Name"]
    tool.range_start.SetExpression(RANGE_START.format(media_in=name))
    tool.range_end.SetExpression(RANGE_END.format(media_in=name))
    tool.frame_offset.SetExpression("")
    tool.SetInput("frame_offset", 0)


def is_default(comp):
    """True for the composition Resolve creates on its own: MediaIn -> MediaOut."""
    tools = tools_of(comp)
    if sorted(reg_id(t) for t in tools) != ["MediaIn", "MediaOut"]:
        return False
    media_out = next(t for t in tools if reg_id(t) == "MediaOut")
    source = upstream(media_out, "Input")
    return source is not None and reg_id(source) == "MediaIn"


def insert(comp):
    """Puts Stabilis between MediaIn and MediaOut of a default composition.

    No comp.Lock() here: changes made while the composition is locked do not
    reach the timeline, and Deliver then renders the clip without the effect.
    MediaOut is connected last, so the timeline sees the finished graph.
    """
    tools = tools_of(comp)
    media_in = next(t for t in tools if reg_id(t) == "MediaIn")
    media_out = next(t for t in tools if reg_id(t) == "MediaOut")
    tool = comp.AddTool(PLUGIN_ID, -32768, -32768)
    if tool is None:
        return None
    tool.ConnectInput("Source", media_in)
    link(tool, media_in)
    media_out.ConnectInput("Input", tool)
    return tool


def stabilize(item):
    """Stabilizes one timeline item; returns a short status line."""
    media = item.GetMediaPoolItem()
    if media is None:
        return "skipped: not a clip from a file"
    comps = [item.GetFusionCompByIndex(i + 1) for i in range(item.GetFusionCompCount())]

    for comp in comps:
        for tool in tools_of(comp):
            if reg_id(tool) == PLUGIN_ID:
                media_in = upstream(tool, "Source")
                if media_in is None or reg_id(media_in) != "MediaIn":
                    return "skipped: Stabilis is not connected to MediaIn in its Fusion composition"
                link(tool, media_in)
                return "updated"

    if len(comps) > 1:
        return "skipped: the clip has several Fusion compositions"
    if comps and not is_default(comps[0]):
        return "skipped: the clip has its own Fusion composition"

    created = not comps
    comp = item.AddFusionComp() if created else comps[0]
    if comp is None:
        return "error: could not add a Fusion composition"
    if insert(comp) is None:
        if created:
            item.DeleteFusionCompByName(item.GetFusionCompNameList()[-1])
        return "error: the Stabilis plugin is not installed (restart Resolve after installing)"
    return "stabilized"


def run(resolve):
    """Stabilizes the selected clips; returns the report: (summary lines, one line per clip)."""
    project = resolve.GetProjectManager().GetCurrentProject()
    timeline = project.GetCurrentTimeline() if project else None
    if timeline is None:
        return ["No timeline is open. Open a timeline and run the script again."], []
    # Selected transitions are in the list since Resolve 21.2.1
    items = [i for i in timeline.GetSelectedClips() or []
             if i.GetType() != "transition" and i.GetTrackTypeAndIndex()[0] == "video"]
    if not items:
        return ["No video clip is selected. Select the clips on the timeline and run the script again."], []
    lines, counts = [], {}
    for item in items:
        try:
            status = stabilize(item)
        except Exception as e:  # report and go on with the other clips
            status = f"error: {e}"
        lines.append(f"{item.GetName()}: {status}")
        kind = status.split(":")[0]
        counts[kind] = counts.get(kind, 0) + 1
    clips = "1 clip" if len(items) == 1 else f"{len(items)} clips"
    return [f"{clips} selected: " + ", ".join(f"{n} {kind}" for kind, n in counts.items()) + "."], lines


# The report window; the same code is in "Stabilis - Update Ranges.py", because
# every file in this folder is an entry of the Scripts menu.


def show_window(text):
    """A window of Resolve's own toolkit."""
    ui = fusion.UIManager  # noqa: F821 (globals of Resolve's script menu)
    dispatcher = bmd.UIDispatcher(ui)  # noqa: F821
    window = dispatcher.AddWindow(
        {"ID": "StabilisReport", "WindowTitle": "Stabilis", "Geometry": [400, 300, 560, 280]},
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
    window.On.StabilisReport.Close = close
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
