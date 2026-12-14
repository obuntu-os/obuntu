---
name: obuntu-make-game
description: Scaffold a lightweight native Wayland or browser-canvas desktop game on Obuntu (Python, Rust or HTML5 canvas) with Obuntu theme integration and a launcher entry.
---

# Obuntu Make Game Skill

1. Scaffold with `obuntu-scaffold app <name> --game --stack webapp` (HTML5 canvas, works offline) or `--stack python` / `--stack rust`. `--game` registers the launcher under `Categories=Game;`.
2. Aim for a steady 60 FPS on integrated Intel and AMD GPUs. Use `obuntu-gpu-run <cmd>` only to test heavy shaders on the discrete NVIDIA GPU.
3. Use keyboard-first controls: `WASD` or the arrow keys to move, `P` to pause, `R` to restart, `Esc` to quit. Handle Wayland window resizing cleanly.
4. Read the colours from `~/.config/obuntu/current/shell.json` so the game matches the active theme.
5. Pygame and SDL2 are not installed by default. Install them into a project `.venv` (`python3 -m venv .venv && .venv/bin/pip install pygame`), never with `sudo pip`.
