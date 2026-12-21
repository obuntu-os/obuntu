# Obuntu shell design tokens

One place for every size, radius, time and state the shell uses: `overlay/usr/share/obuntu/quickshell/theme/Theme.qml`.
Colours come from the 11-colour theme palette (`Theme.c.*`, dark and light); everything else is below.
`tests/test-qml-design-tokens.py` (part of `tests/run-unit-tests.sh`) fails when a panel, overlay or control
hard-codes a value that has a token. Put `lint-ok: <reason>` on the line (or the line above) for a real exception
(for example white text over a wallpaper photo).

| Group | Tokens |
|---|---|
| Type (px) | `textXs` 10 · `textSm` 11 · `textMd` 12 · `text` 13 · `textLg` 15 (panel titles) · `textXl` 20 · `textDisplay` 26; glyphs `iconSm` 13 · `icon` 16 · `iconLg` 20 |
| Spacing (4 px grid) | `space1` 4 · `space2` 8 · `space3` 12 · `space4` 16 · `space5` 24 (`gap` 8, `pad` 14) |
| Radii | `radiusXs` 4 (chips, small bars) · `radiusSm` 6 · `radiusMd` 8 (rows, buttons, inputs) · `radius` 10 (cards) · `radiusLg` 14 (panels). Circles and pills use `width / 2` or `height / 2`, never a number. |
| Sizes | `controlH` 32 (buttons, inputs) · `rowH` 36 · `chipH` 24 |
| Motion | `fast` 110 (hover, press) · `normal` 180 (toggles, open) · `slow` 280 · `pulse` 1400 (live indicators) · curve `Theme.easing` (OutCubic) |
| States | `hoverAlpha` · `selectedAlpha` · `activeAlpha` · `pressAlpha` · `disabledOpacity`; focus ring `focusRing` / `focusWidth` (accent, or the text colour when the accent is too faint) |
| Text on a fill | `Theme.onColor(fill)`, `Theme.onAccent`, `Theme.onRed`: white or near-black, whichever contrasts more (bright accents get dark text) |

## Reduced motion

`appearance.json` `"reduce_motion": true` (set by `obuntu-toggle animations`, which also turns Hyprland animations off) or
`OBUNTU_REDUCE_MOTION=1` makes `fast`, `normal`, `slow` and `pulse` zero. Everything bound to them snaps, and the breathing
dots (listening, connecting, task running) stay steady.

## Building blocks (`quickshell/controls`)

`ObButton` (idle, hover, pressed, disabled, focus) · `ObToggle` · `ObSlider` · `ObRow` · `ObField` ·
`ObSection` (section header with optional action) · `ObChip` (status tag or one choice in a row) ·
`ObState` (one look for empty, loading and error, with an optional retry button; errors are announced to screen readers).

## Contrast

`Theme.readable()` nudges a theme's `muted` text colour until it reaches 4.5:1 on both `bg` and `surface` (panels and cards sit on
`surface`). Before this, only `bg` was checked, so in 15 of the 25 shipped themes muted text on cards stayed under 4.5:1; now none do.
