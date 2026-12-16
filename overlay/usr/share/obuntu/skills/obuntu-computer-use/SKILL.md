---
name: obuntu-computer-use
description: Control the Obuntu desktop (Ubuntu 26.04 LTS + Hyprland + Quickshell) safely and reliably using semantic AT-SPI2 trees, local OCR, Set-of-Mark visual grounding, and live on-screen HUD overlays — works even with small local or text-only models.
---

# Obuntu Computer Control Skill

Obuntu includes a built-in, semantic-first desktop automation stack (`obuntu-computer` and the `obuntu-computer` MCP server via `obuntu-mcp --computer`).

## Golden Rules (Fast, Reliable, Low-Token)
1. **Never guess raw pixel coordinates.** Always call `computer_observe()` (or `obuntu-computer observe`) first to get numbered semantic element IDs (`b1` from live Browser CDP DOM, `e1` from AT-SPI2, and `t1` from local Tesseract OCR).
2. **Use 1-step deterministic shortcuts, browser CDP & macros before clicking menus:**
   - Run a saved user workflow in 1 step: `computer_macro(action="play", name="...", params="...")` (or `obuntu-computer macro record/save-last/play`)
   - Run a built-in app/system playbook: `computer_recipe(name="web_search", arg="ubuntu 26.04")`, `new_tab`, `reopen_tab`, `reload`, `find_in_page`, `open_location`, `toggle_nightlight`, `clipboard_history`
   - Control open Chromium/Brave/Chrome tabs & DOM cleanly: `computer_browser(action="status|launch|tabs|switch_tab|open_tab|close_tab|navigate")`
   - Read an entire webpage or window in 1 step without scrolling blindly: `computer_extract_text()` / `obuntu-computer read`
   - Open or focus an app: `computer_open_app("brave")` / `obuntu-computer open-app brave`
   - Visit a website: `computer_open_url("https://...")` / `obuntu-computer open-url https://...`
   - Switch windows: `computer_focus_window("foot")` / `obuntu-computer focus foot`
   - Fill & submit a field in one step: `computer_type(target="b1", text="query", submit=true)` (uses direct CDP DOM / AT-SPI2 semantic fill before Wayland `wtype` fallback)
   - Full mouse control when needed: `computer_click` (left/right/middle, single/double/triple), `computer_hover` (reveal dropdowns/tooltips), and `computer_drag` (native Wayland drag-and-drop / sliders)
3. **Borrow vision only when needed:** If an icon or canvas control is missing from the semantic/OCR element list, call `computer_locate_visual("description")` — Obuntu renders a Set-of-Mark + A1..H6 grid screenshot and queries the configured local/hybrid vision grounder, returning a clickable ID or grid cell even if you are a text-only model!
4. **Guide without taking over:** When explaining how to do something in a GUI app, prefer `computer_annotate(target="e4", label="Click here")` (or `obuntu-computer guide "<goal>"`) to highlight controls visually on screen without moving the user's mouse.
5. **Respect human control & safety gates:**
   - The user can take back control at ANY instant by physically moving their mouse, pressing `Esc` twice, pressing `Super+Shift+Escape`, or clicking `[Stop]` on the HUD pill.
   - If a tool reports `ABORTED` or `DENIED`, stop immediately and ask the user how to proceed.
   - If a tool answers `PAUSED: screen locked`, the owner's screen is locked: nothing was done (never type into a lock screen). Do not retry in a loop; wait, tell the owner you are paused, and carry on once they unlock.
   - Always call `computer_stop()` (or `obuntu-computer stop`) when done so the HUD overlay clears cleanly.
