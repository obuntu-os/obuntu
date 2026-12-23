#!/usr/bin/env python3
"""Browser preview only: show the bar and the dock first, load the other panels a little later.

    split-shell.py QUICKSHELL_DIR

A browser tab needs about 40 seconds to read the whole shell and 7 for the bar and the dock. This moves everything else
from shell.qml to Late.qml in the image, which is loaded in the background. Nothing is left out. If shell.qml no longer
looks as expected, it is left as it is (slower, but complete) and a warning is printed.
"""
import pathlib
import re
import sys

root = pathlib.Path(sys.argv[1])
s = (root / "shell.qml").read_text(encoding="utf-8")


def cut(start, end):
    global s
    i = s.index(start)
    j = s.index(end, i) if end else s.rstrip().rindex("}")
    part, s = s[i:j], s[:i] + s[j:]
    return part


try:
    late = cut("    // Top bar settings", "    // Bottom dock with pinned apps")
    late += cut("    // Native Obuntu Command Menu overlay", "    // User plugins:")
    late += cut("    // Native forms for scripts", None)
    for name in ("theme", "diagState", "monState", "pilotState"):
        late = late.replace(f"root.{name}", f"late.shell.{name}")
    late = late.replace("variantRoots: [bars, docks, desks]", "variantRoots: [late.shell.barList, late.shell.dockList, desks]")
    if re.search(r"\broot\.", late):
        raise ValueError("a panel uses something of the shell this script does not know")
    for a, b in (("panel: quickPanel", "panel: later.item ? later.item.quick : null"), ("barPanel: barPanel", "barPanel: later.item ? later.item.bar : null"),
                 ("notifyPanel: notifyCenter", "notifyPanel: later.item ? later.item.notify : null")):
        if s.count(a) != 1:
            raise ValueError(f"{a!r} is there {s.count(a)} times")
        s = s.replace(a, b)
    s = s.replace("onFocusedScreen(desks)", "onFocusedScreen(later.item ? later.item.desktops : ({}))")
    left = re.findall(r"\b(?:quickPanel|barPanel|notifyCenter|desks|menuOverlay|aiOverlay)\b(?!:)", re.sub(r"//.*", "", s))
    if left:
        raise ValueError(f"still used by the first part: {left}")
    imports = s[s.index("import Quickshell\n"):s.index("ShellRoot")]
    s = s.rstrip()[:-1] + '''
    readonly property var barList: bars
    readonly property var dockList: docks
    LazyLoader { id: later; source: Qt.resolvedUrl("Late.qml"); onItemChanged: if (item) item.shell = root }
    Timer { interval: 12000; running: true; onTriggered: later.loading = true }
}
'''
    late = (imports + "Scope {\n    id: late\n    property var shell: ({ theme: Theme.c, diagState: ({}), monState: ({}), pilotState: ({}), barList: ({}), dockList: ({}) })\n"
            "    readonly property var quick: quickPanel\n    readonly property var bar: barPanel\n    readonly property var notify: notifyCenter\n"
            "    readonly property var desktops: desks\n\n" + late + "}\n")
except ValueError as why:
    print(f"WARNING: the preview's shell was not split: {why}", file=sys.stderr)
    sys.exit(0)
(root / "shell.qml").write_text(s, encoding="utf-8")
(root / "Late.qml").write_text(late, encoding="utf-8")
print("preview shell: bar and dock first, the other panels after")
