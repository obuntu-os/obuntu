<img src="site/obuntu-logo.svg" alt="" width="72" height="72">

# Obuntu

**Get Linux approved at work.**

Obuntu is genuine Ubuntu 26.04 LTS, so the security review says yes. Then it gives you the desktop you would have built yourself: tiling windows, everything on the keyboard, AI that never leaves the laptop, and an undo button for the whole OS.

**[Boot it in your browser](https://jordan-hall.github.io/obuntu/#try)**: a real Linux kernel compiled to WebAssembly runs Ubuntu 26.04.1 and the Obuntu tools in a browser tab. Run `cat /etc/os-release` or `obuntu-diag` and check the claims yourself. No install, and nothing you type leaves your computer.

[Download the ISO](https://github.com/Jordan-Hall/obuntu/releases) · [Website](https://jordan-hall.github.io/obuntu/) · [CE+ & Qualys guide](docs/CYBER-ESSENTIALS-PLUS-AND-QUALYS.md)

---

## Why Obuntu exists

Linux on a work laptop usually means a compromise:

| You usually choose between… | Obuntu gives you both |
|---|---|
| A distro your security team can audit **or** a desktop you enjoy | Genuine Ubuntu LTS that passes Qualys and Cyber Essentials Plus, running a tiling, keyboard-driven Hyprland desktop |
| A stable base **or** current tools | LTS foundation, security fixes within hours, desktop tooling kept current |
| Useful AI **or** keeping client data private | Dictation, diagnostics and an assistant that run on your own hardware by default |

## Six reasons to run it

1. **Scanners see genuine Ubuntu.** Every package comes from Canonical's own repositories and `/etc/os-release` is untouched. Qualys, Nessus and OpenVAS match everything to Ubuntu Security Notices, with no exceptions to file. The only extra package is `quickshell`, rebuilt daily against Ubuntu's Qt6 and GPG-signed.
2. **Patches in hours, not weeks.** Updates come straight from `resolute-security` with no delayed mirror. A 4-hour update timer plus `fwupd` firmware updates keeps you well inside the 14-day CE+ patch window. The top bar shows when a reboot is due.
3. **An undo button for the whole OS.** The installer defaults to Btrfs (`@` + `@home`), and Snapper snapshots the system before and after every `apt` transaction. If an upgrade breaks something, boot the earlier snapshot from the normal GRUB menu. Works with Secure Boot and LUKS2.
4. **AI that stays on your machine.** Local Whisper dictation (`Alt+Space`, UK-keyboard safe), Ollama-backed diagnosis, and `obuntu-ai`, which finds and benchmarks the fastest model your hardware can run. Cloud providers stay off and PII redaction stays on until an admin changes [`ai-policy.toml`](overlay/etc/obuntu/ai-policy.toml). Coding agents such as Claude Code or Cursor can read system health and CE+ status through the read-only `obuntu-mcp` server, and `obuntu-ai-sandbox --offline` runs untrusted AI tools with no network and no access to `~/.ssh`.
5. **Fast, light, keyboard-first.** Hyprland tiling, one command menu on `Super+Space`, a shared Foot terminal server, zstd ZRAM and 16 coordinated themes. GNOME is removed completely, so you start with more free RAM and less to patch.
6. **Audit evidence in one command.** `obuntu-diag --evidence` writes a control-by-control report, JSON results, the full package inventory and your OS identity into one folder for the assessor.

## Who it's for

- **Developers on managed laptops** who want their own tiling, terminal-first setup on an OS IT already supports and scans.
- **Consultancies and small teams** that need Cyber Essentials Plus on Linux workstations without a full-time sysadmin.
- **Linux users tired of breakage** who want a modern Wayland desktop on an LTS base, with a snapshot to boot back into.

## Secure by default

Every control is a standard Ubuntu component, switched on and set up, and your security team can check each one with a normal command:

- UEFI Secure Boot with Canonical's signed shim, kernel and GRUB2
- LUKS2 full-disk encryption, set up in the installer
- `ufw` deny-incoming, AppArmor enforcing, `auditd` and `fail2ban`
- 5-minute screen lock, no passwordless sudo, no autologin
- A signed catalogue of approved software (`obuntu-pkg`) in place of random PPAs
- RAM-only clipboard with one-key wipe
- Qualys Cloud Agent enrolment: `obuntu-qualys-check --setup`

The full control mapping is in [docs/CYBER-ESSENTIALS-PLUS-AND-QUALYS.md](docs/CYBER-ESSENTIALS-PLUS-AND-QUALYS.md).

## Everyday keys

| Action | Keys |
|---|---|
| Command menu (apps, settings, themes, install, Tailscale, security, `=calc`, `/files`, `?ai`, `!cmd`) | `Super+Space` |
| Quick actions | `Super+Ctrl+Alt+Space` |
| Terminal (shared Foot server) | `Super+Return` |
| Instant local AI bar / AI agent scratchpad | `Super+A` / `Super+X` |
| Keep-Awake app picker / drop zone (stays awake on AC, screen still locks) | `Super+Ctrl+Alt+A` / `Super+Shift+K` |
| Voice dictation (OpenWhisper, UK AltGr-safe) | `Alt+Space` |
| AI Hub, live model discovery & benchmarks | `Super+Ctrl+X` |
| Every shortcut, read live from your config | `Super+K` |
| New app, service, plugin or theme (optionally handed to your AI agent) | `Super+Alt+N` |

## Build things on it

`obuntu-scaffold` sets up new projects offline. Each one comes with tests, an `AGENTS.md` (also linked as `CLAUDE.md`) and a `Makefile`. Add `--ai "what to build"` to open your default coding agent in the new project with the matching Obuntu skill already loaded.

```bash
obuntu-scaffold app notes --stack qml                 # Qt6/QML, python, rust or webapp; appears in the launcher straight away
obuntu-scaffold service api --stack go --db postgres  # fastapi, go, node, rust, laravel, rails or dotnet
obuntu-scaffold plugin cpu-temp                       # Quickshell widget, loaded automatically by the bar
obuntu-scaffold theme midnight --from nord            # live theme for Hyprland, Quickshell, Foot, Mako, tmux and Neovim
tdl                                                   # tmux workspace: editor | AI agent | shell
fip devbox 5432 8080                                  # forward remote ports to 127.0.0.1 over SSH
```

Services bind to `127.0.0.1`, run as a non-root user with all capabilities dropped, and use rootless Podman for their databases. Eight Obuntu agent skills (`obuntu-skills list`) are linked into Claude Code, Codex and `~/.agents/skills` at every login, and any skills you write yourself are left untouched.

## Get started

### Fresh install

Download a single-file ISO (about 1.9 GB) from [GitHub Releases](https://github.com/Jordan-Hall/obuntu/releases), flash it to USB or add it to Ventoy, and boot with Secure Boot on. The installer handles Wi-Fi, LUKS2 encryption and your user account. Storage defaults to encrypted Btrfs, so bootable OS rollback works from the first boot; you only confirm the target disk and set a passphrase.

| Platform | Image |
|---|---|
| Intel / AMD 64-bit | `obuntu-26.04.1-amd64.iso` |
| ARM 64-bit | `obuntu-26.04.1-arm64.iso` |

Drivers, including NVIDIA and hybrid-GPU laptops, are detected with Ubuntu's own `ubuntu-drivers`.

### Convert an existing Ubuntu 26.04 machine (no custom ISO needed)

Already running stock Ubuntu 26.04 LTS? Run the interactive customizer script (not bundled in the ISO). Obuntu's opinionated stack is pre-selected by default, and you can toggle individual pieces from stock Ubuntu vs Obuntu — anything you replace (like GNOME or telemetry) is cleanly uninstalled, while your files, `snapd`, CUPS, browsers, and official Ubuntu identity stay intact:

```bash
curl -fsSL https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/obuntu-customize.sh | sudo bash
```

For unattended full conversion with Obuntu's defaults:

```bash
curl -fsSL https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/obuntu-customize.sh | sudo bash -s -- --defaults
```

## FAQ

**Is Obuntu a new Linux distribution?**
No, and that is deliberate. It is Ubuntu 26.04 LTS plus configs and scripts under `/usr/local/bin`, `/usr/share/obuntu` and `/etc/obuntu`. Your support contracts, scanner signatures and Ubuntu documentation all still apply.

**Can I still use snaps, printers and my usual browser?**
Yes. snapd, CUPS, ModemManager and browsers are kept. Only the GNOME desktop and its bundled apps are removed.

**Where did the desktop design come from?**
The keyboard-first workflow builds on ideas from the Hyprland community, including Omarchy. Obuntu brings that way of working to an LTS base that enterprises already run, and adds the compliance, recovery and private-AI tools those environments need. See [docs/OMARCHY-PARITY-MATRIX.md](docs/OMARCHY-PARITY-MATRIX.md) for the detail.

## Repository layout

| Path | Contents |
|---|---|
| `overlay/` | Everything Obuntu adds to a system: desktop configs, themes, `obuntu-*` tools, hardening |
| `iso/` | Autoinstall and GRUB config for the bootable images |
| `scripts/` | Build the Quickshell `.deb`, signed APT repo, ISO; install the overlay |
| `site/` | The project website, published to GitHub Pages with the APT repo. `site/try/` builds the in-browser demo image (Ubuntu 26.04.1 arm64 + Obuntu tools) for [unkernel](https://github.com/pithings/unkernel); `scripts/build-site.sh` assembles it all |
| `tests/` | Package and ISO verification |
| `docs/` | Compliance guide and feature matrix |

Build everything locally with `make all` (Quickshell package, APT repo, ISO, tests).

---

Obuntu is an independent community project and is not affiliated with or endorsed by Canonical Ltd. Ubuntu is a registered trademark of Canonical Ltd.
