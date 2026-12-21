#!/usr/bin/env python3
"""Offscreen harness: turn layer-shell windows into plain stub windows.

Drops every `WlrLayershell.x: ...` binding (including ones that continue over
several lines), keeps the namespace as `stubName`, and swaps PanelWindow for
PanelWindowStub. Usage: rewrite.py FILE...
"""
import re
import sys

CONT = re.compile(r"^\s*(\?|:|\|\||&&|\+|-|\.)")


def balance(s):
    return s.count("(") + s.count("[") + s.count("{") - s.count(")") - s.count("]") - s.count("}")


def rewrite(text):
    out, lines, i = [], text.split("\n"), 0
    while i < len(lines):
        ln = lines[i]
        m = re.match(r"^(\s*)WlrLayershell\.(\w+)\s*:(.*)$", ln)
        if not m:
            out.append(re.sub(r"\b(PanelWindow|FloatingWindow)\b", "PanelWindowStub", ln))
            i += 1
            continue
        stmt = [ln]
        depth = balance(m.group(3))
        i += 1
        while i < len(lines) and (depth > 0 or CONT.match(lines[i])):
            depth += balance(lines[i])
            stmt.append(lines[i])
            i += 1
        rest = "\n".join(stmt)[len(m.group(0)) - len(m.group(3)):]
        if m.group(2) == "namespace":
            out.append(m.group(1) + "stubName:" + rest)
        elif m.group(2) == "keyboardFocus":
            # keep it observable: does this window take the keyboard right now?
            out.append(m.group(1) + "stubKeyboard: (" + rest.strip() + ") !== WlrKeyboardFocus.None")
    return "\n".join(out)


for p in sys.argv[1:]:
    with open(p) as f:
        s = f.read()
    with open(p, "w") as f:
        f.write(rewrite(s))
