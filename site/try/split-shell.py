#!/usr/bin/env python3
"""Browser preview image hook: give Late.qml a 12-second delay so the bar, dock and terminal finish downloading first.

    split-shell.py QUICKSHELL_DIR

shell.qml already splits TopBar/Dock from Late.qml (default 50 ms on real hardware). In the WebAssembly browser
preview, extending that default delay to 12000 ms lets the bar and dock appear before the browser fetches the rest.
"""
import pathlib
import re
import sys

root = pathlib.Path(sys.argv[1])
shell = root / "shell.qml"
late = root / "Late.qml"
s = shell.read_text(encoding="utf-8")

if not late.is_file() or 'Qt.resolvedUrl("Late.qml")' not in s:
    print("WARNING: expected native shell.qml + Late.qml split", file=sys.stderr)
    sys.exit(0)

new, n = re.subn(r"(\(!isNaN\(v\) && v >= 0\) \? v : )\d+(;)", r"\g<1>12000\g<2>", s, count=1)
if n != 1:
    print("WARNING: could not adjust deferMs default in shell.qml", file=sys.stderr)
    sys.exit(0)

shell.write_text(new, encoding="utf-8")
print("preview shell: bar and dock first, Late.qml after 12000 ms")
