---
name: obuntu-make-theme
description: Create and activate an Obuntu theme that live-reloads Hyprland, Quickshell, Foot, Mako, Fuzzel, Btop, Tmux, Neovim and Hyprlock from one 11-colour palette.
---

# Obuntu Make Theme Skill

1. Scaffold with `obuntu-scaffold theme <name> [--from <existing-theme>]`. This writes `~/.config/obuntu/themes/<name>/theme.toml` (`[theme]` name, display_name, appearance) and `colors.toml` (`[colors]`). Run `obuntu-theme-set --list` to see the themes you can fork.
2. Set all 11 colours in `colors.toml`: `bg`, `surface`, `fg`, `muted`, `accent`, `accent2`, `border`, `red`, `green`, `yellow`, `cyan`. Keep `fg` on `bg` at a contrast ratio of 7:1 or better, and `muted` on `bg` at 4.5:1 or better. Set `appearance = "light"` for light palettes.
3. Apply with `obuntu-theme-set <name>`. Check the result in a terminal, the top bar and `Super+Space`.
4. Undo with `obuntu-theme-set --rollback`. Never edit `/usr/share/obuntu/themes/`.
