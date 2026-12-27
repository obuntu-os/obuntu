---
name: obuntu-make-theme
description: Create and activate an Obuntu theme that live-reloads Hyprland, Quickshell, Foot, Mako, Fuzzel, Btop, Tmux, Neovim and Hyprlock from one 11-colour palette.
---

# Obuntu Make Theme Skill

1. Scaffold with `obuntu-scaffold theme <name> [--from <existing-theme>]`. This writes `~/.config/obuntu/themes/<name>/theme.toml` (`[theme]` name, display_name, appearance) and `colors.toml` (`[colors]`). Run `obuntu-theme-set --list` to see the themes you can fork.
2. Set all 11 colours in `colors.toml`: `bg`, `surface`, `fg`, `muted`, `accent`, `accent2`, `border`, `red`, `green`, `yellow`, `cyan`. Keep `fg` on `bg` at a contrast ratio of 7:1 or better, and `muted` on `bg` at 4.5:1 or better. Set `appearance = "light"` for light palettes.
3. Apply with `obuntu-theme-set <name>`. Check the result in a terminal, the top bar and `Super+Space`.
4. Undo with `obuntu-theme-set --rollback`. Never edit `/usr/share/obuntu/themes/`.

## Glass surfaces (optional)

Add a `[glass]` table to `theme.toml` and the bar, dock, panels, menus, notifications, lock screen, terminals and window
frames become see-through with blur, a bright rim and soft shadows. Without the table everything stays solid. Fork
`liquid-glass` (dark) or `liquid-glass-light`. Any key can be left out:

| Key | Default | What it does |
|---|---|---|
| `panel_opacity`, `bar_opacity` | 0.62, 0.60 | how solid panels / the bar are (0.5 to 1) |
| `card_opacity`, `window_opacity` | 0.50, 0.80 | cards inside a panel / terminals and Obuntu windows |
| `edge`, `shadow` | 0.55, 0.35 | strength of the bright rim / of shadows (0 to 1) |
| `radius` | 22 | corner radius of panels; menus and the dock scale from it |
| `blur_size`, `blur_passes` | 8, 3 | blur; each extra pass costs graphics time |
| `blur_brightness`, `blur_vibrancy` | 0.75, 0.25 | below 1 darkens what shows through, which keeps light text readable |

Check it over a white and a black picture: text must stay at 4.5:1 or better (`tests/test-qml-design-tokens.py` works this
out for built-in themes). Glass goes solid by itself in Quiet power mode and with `obuntu-toggle transparency off`.
This is blur, not refraction: nothing bends what is behind it.
