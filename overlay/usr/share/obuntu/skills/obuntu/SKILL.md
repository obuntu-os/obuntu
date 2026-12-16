---
name: obuntu
description: Understand and safely customise Obuntu (Official Ubuntu 26.04 LTS + Hyprland + Quickshell + Cyber Essentials Plus). Use whenever modifying desktop configs, keybindings, themes, monitors, or services on Obuntu.
---

# Obuntu System Skill

Obuntu is genuine **Ubuntu 26.04.1 LTS** with GNOME stripped out and a thin Hyprland + Quickshell desktop layered under `/usr/local/bin/`, `/usr/share/obuntu/`, and `/etc/obuntu/`.

## Hard Safety Rules (Never Break These)
1. **Never edit `/etc/os-release`, `/etc/lsb-release`, or Canonical's signed kernel.** Qualys Guard and Cyber Essentials Plus rely on official Ubuntu identity.
2. **Never install GNOME or XFCE desktop sessions (`gnome-shell`, `gdm3`, `mutter`, `ubuntu-desktop`, `xfce4-session`, `xfwm4`, `xfdesktop4`, `xfce4-panel`, `lightdm`, `xubuntu-desktop`).** They are APT-pinned out in `/etc/apt/preferences.d/99-obuntu-no-gnome` (keeping standalone `thunar` intact).
3. **Always put user overrides in `~/.config/`, never overwrite `/usr/share/obuntu/`.**
   - Hyprland overrides: `~/.config/hypr/user.conf` (reload with `hyprctl reload`)
   - Quickshell user plugins: `~/.config/quickshell/obuntu/plugins/`
   - Custom themes: `~/.config/obuntu/themes/<name>/colors.toml` (plus `theme.toml`; create one with `obuntu-scaffold theme <name>`)
   - Active live theme tokens (JSON): `~/.config/obuntu/current/shell.json`
   - Keep-Awake apps: `~/.config/obuntu/keep-awake-apps.conf`
4. **Snapshot before risky changes:** save desktop settings with `obuntu-recovery snapshot "before-<change>"`. Whole-OS snapshots (`obuntu-recovery os-snapshot`) only work on a Btrfs root with Snapper; standard Obuntu installs use LUKS2 + LVM + ext4, so check `obuntu-recovery status` first and otherwise back up the files you change.
5. **Respect Cyber Essentials Plus:** never add `NOPASSWD` to sudoers, never disable `ufw` or `apparmor`, and keep `obuntu-ai` PII redaction on.

## Useful Built-in Commands
- Read-only system context via MCP: `obuntu-mcp` (`obuntu_system_health`, `obuntu_security_audit`, `obuntu_hardware_info`, `obuntu_snapshots_list`, `obuntu_journal_errors`, `obuntu_ai_models`)
- Hardware / GPU offload: `obuntu-gpu-run <cmd>` (NVIDIA PRIME offload while keeping RTX asleep at 0 W idle)
- Performance modes: `obuntu-power mode hyper|balanced|quiet` and `obuntu-power zram lz4|zstd|off`
- Scaffolding: `obuntu-scaffold app|service|plugin|theme <name>` (add `--ai "<what to build>"` to hand off to the default agent), `obuntu-scaffold stacks`, or `Super+Alt+N`
- Dev workflow: `tdl` (tmux editor, agent and shell), `fip <host> <port>` (SSH port forward), `obuntu-dev db start postgres|redis`, `obuntu-dev agent <name>`
- Skills: `obuntu-skills list|sync|show <name>|new <name>` (custom skills live in `~/.agents/skills/`)
