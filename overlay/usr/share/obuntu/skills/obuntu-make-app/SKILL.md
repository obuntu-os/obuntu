---
name: obuntu-make-app
description: Scaffold, theme-sync, test, and install a native Wayland desktop application on Obuntu (Qt6/QML, Python, Rust, or isolated WebApp) that appears cleanly in the app launcher.
---

# Obuntu Make App Skill

Use this skill when creating a new native desktop utility or GUI app for Obuntu.

## Workflow
1. **Scaffold first:** Run `obuntu-scaffold app <app-name> --stack <qml|python|rust|webapp>`. The default, `qml`, runs natively on Ubuntu's Qt6/Quickshell stack with minimal RAM. The scaffold writes `AGENTS.md` (linked as `CLAUDE.md`), a `Makefile` with `test` and `run` targets, the launcher and the entrypoint. Run `obuntu-scaffold stacks` to see which toolchains are installed.
2. **Sync with live Obuntu theme tokens:** Read `~/.config/obuntu/current/shell.json` (`colors.bg`, `colors.surface`, `colors.fg`, `colors.muted`, `colors.accent`, `colors.border`, `colors.red`, `colors.green`, `colors.cyan`) and watch it for live theme changes.
3. **Keep it Omarchy-thin:** Crisp `1px` borders, `0-2px` corner radius, `JetBrains Mono` / `Inter`, keyboard-first navigation (`Esc` closes, `/` focuses search, `j`/`k` or arrows navigate).
4. **Install cleanly into user space (never pollute `dpkg` unless explicitly building a signed `.deb`):**
   - Binary/entrypoint: `~/.local/bin/<app-name>`
   - Desktop launcher: `~/.local/share/applications/<app-name>.desktop` (shows up immediately in `Super+Alt+Space`)
5. **Test before finishing:** Run `make test` and `desktop-file-validate ~/.local/share/applications/<app-name>.desktop`.
6. **Workspace:** Run `tdl` in the project for a tmux layout with the editor, the default AI agent and a shell.
