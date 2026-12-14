---
name: obuntu-make-plugin
description: Scaffold, validate, and hot-reload a custom Quickshell widget, top-bar module, or overlay plugin for Obuntu.
---

# Obuntu Make Plugin Skill

Use this skill when extending Obuntu's Quickshell desktop shell with a custom bar widget, pop-up overlay, or status module.

## Rules
1. **Scaffold with:** `obuntu-scaffold plugin <plugin-name>`. This creates `~/.config/quickshell/obuntu/plugins/<plugin-name>/shell.qml`, and the main Obuntu shell loads every plugin in that folder automatically. To turn a plugin off without deleting it, run `touch <plugin-dir>/disabled`.
2. **Match Obuntu's 24px flush Omarchy Quattro aesthetic:**
   - Monochrome Nerd Font glyphs (`Symbols Nerd Font Mono` is pre-installed).
   - No bulky rounded pill boxes; stay silent/hidden unless active or alerting.
   - Bind every colour to `theme.bg`, `theme.surface`, `theme.fg`, `theme.muted`, `theme.accent`, `theme.border`, `theme.red`, `theme.green`, `theme.yellow`, `theme.cyan`.
3. **Laptop battery & D3cold safety:**
   - Never poll faster than every `5000 ms` unless event-driven via `FileView` / `Socket`.
   - Never call `nvidia-smi` inside a periodic timer (it wakes a sleeping D3cold RTX laptop GPU). Read `/run/obuntu/monitor.json` instead.
4. **Validate and reload:** Preview the plugin on its own with `quickshell -p ~/.config/quickshell/obuntu/plugins/<plugin-name>`, then run `obuntu-shell-launcher` to reload the main shell. A QML error in a plugin only stops that plugin from loading; the rest of the bar keeps working.
