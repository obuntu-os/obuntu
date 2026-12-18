# tools/vm: throwaway Obuntu VMs for training data

Stage one of the computer-use training-data pipeline (plan: `docs/OBUNTU-MODELS-PLAN.md`).
`obuntu_vm.py` installs the released Obuntu ISO into a headless QEMU VM with no one watching, boots
throwaway copies of it, and runs `guest/obuntu_capture.py` inside the copy's own Hyprland session.
That script screenshots Obuntu's desktop and labels each screenshot from the accessibility (AT-SPI) tree.
The results come back as a `gen_ui_grounding.py` capture directory, and `records.jsonl` is built from it.

Nothing here starts a compositor, takes a screenshot or sends input on the host. Hyprland, grim and the
apps only ever run inside the guest.

## Quick start

```bash
sudo apt install --no-install-recommends qemu-system-x86 qemu-utils ovmf xorriso   # host, once
python3 tools/vm/obuntu_vm.py fetch          # latest release's amd64 ISO -> ~/obuntu-models/vm, sha256-checked
python3 tools/vm/obuntu_vm.py build-base     # unattended install -> base/base.qcow2 (about 15 min)
python3 tools/vm/obuntu_vm.py capture --target 220   # clone, boot, capture, copy back, destroy
```

`capture` writes to `~/obuntu-models/data/grounding/cap-<date>/`:
`images/*.png`, `a11y/*.json`, `baselines/*.png`, `captures.json`, `records.jsonl`, `manifest.json`
and `run-report.json` (timings, VM peak RAM and CPU seconds). None of it goes into git.

By hand:

```bash
python3 tools/vm/obuntu_vm.py clone c1
python3 tools/vm/obuntu_vm.py boot c1                 # prints the 127.0.0.1 SSH port
python3 tools/vm/obuntu_vm.py ssh c1 -- hyprctl -j monitors   # (needs the session env; see obuntu_capture.Session)
python3 tools/vm/obuntu_vm.py push c1 file.py datagen/
python3 tools/vm/obuntu_vm.py pull c1 capture /tmp/out
python3 tools/vm/obuntu_vm.py destroy c1             # stops only that QEMU PID and deletes the clone
python3 tools/vm/obuntu_vm.py status
```

## How the base image is built

* The ISO comes from the latest GitHub release. Its link comes from the release notes and its hash from
  the release's `SHA256SUMS`. A partial download resumes, and a bad hash is never renamed into place.
* QEMU boots the ISO's own `casper/vmlinuz` and `initrd` directly with `autoinstall ds=nocloud`. A NoCloud
  seed disk labelled `CIDATA` supplies the autoinstall config. This skips the ISO's interactive guided
  installer (`early-commands` on VT 8 and `interactive-sections`), which can't be answered headless.
  The late-commands are the ISO's own (copy `/cdrom/obuntu-overlay`, run `install-obuntu-overlay.sh`), so
  the guest is installed the same way a user's machine is. The only differences are storage (`direct`,
  no LUKS) and the datagen additions below.
* Each build generates a new throwaway account (`demoXXXX`, "Demo User", random password, stored only as
  a SHA-512 crypt hash in the seed) and a new ed25519 key. SSH accepts keys only. The password and key
  are kept in `base/` (mode 600) for debugging and are never a real account.
* Datagen-only additions in the guest: the marker `/etc/obuntu-datagen/disposable`, passwordless sudo
  for the demo user, greetd `initial_session` autologin into `obuntu-session`, a one-shot
  `ufw allow 22/tcp`, and the accessibility environment (`QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1` etc.).
* When the install finishes, `base.qcow2` is made read-only and becomes the backing file for every clone.
  The seed, kernel, initrd and logs are deleted.

## Isolation rules (enforced in code)

`check_isolation()` runs on every QEMU command line before launch and refuses anything that breaks
these rules. `tests/test_obuntu_vm.py` covers each one.

* `-display none -nodefaults -monitor none`: no VNC, SPICE, SDL or GTK display, and no QMP or GDB.
* Graphics: `virtio-gpu-pci` (2D) only. No virgl, `gl=on`, `egl-headless`, `/dev/dri`, VFIO or other
  passthrough. The guest renders in software (Mesa llvmpipe).
* Devices: only virtio-gpu, virtio-net and virtio-rng. No USB, no host input devices, and no shared
  folders (`-virtfs`, virtiofs and SMB are refused).
* Network: `-netdev user` (NAT) only. The single host forward is SSH, on `127.0.0.1:<random port>`.
* Caps: at most 4 vCPUs and 8 GiB RAM, KVM acceleration, QEMU under `nice -n 10`, and one VM at a time
  (`flock` on `vm/.vm.lock`, plus a check for running clones).
* Stopping a VM only ever signals the PID this tool recorded. It first checks that `/proc/PID/cmdline`
  is `qemu-system-x86_64` with this clone's disk.
* The VM directory and the data directory must be outside the git repository.

## How the guest knows it is the datagen VM

The capture script in the guest, and the capture stage of `tools/datasets/gen_ui_grounding.py`, refuse
to run unless all of these hold:

1. `--disposable-vm` is passed and `OBUNTU_DATAGEN_DISPOSABLE=1` is set.
2. `gen_ui_grounding.in_disposable_vm()` is true:
   * `/sys/class/dmi/id/product_name` is `obuntu-datagen-vm`. The host sets this with `-smbios` on
     the QEMU command line, so real hardware never reports it.
   * The seed's marker file exists.
   * `systemd-detect-virt --vm` reports a hypervisor.

`gen_ui_grounding`'s "a Wayland/X11 session socket is visible" refusal still applies everywhere except
that VM. Inside it, the throwaway Hyprland session is exactly what gets captured.

## Dock window previews (`guest/dock_previews_e2e.py`)

Proves the dock's hover popover and window picker with the real pointer and keys inside a clone (hover delay, leave,
picker with Down+Enter / Esc, close ×, minimised window, second click cycling, previews Off) and saves screenshots of
the guest's own screen. Clone, boot, `sync_overlay`, push `guest/dock_previews_e2e.py`, `guest/obuntu_capture.py` and
`tools/datasets/gen_ui_grounding.py` to `datagen/`, run it, `pull` its `--out` directory, `destroy`. Do not restart the
shell by hand in the clone (the release's launcher puts its own files back); `sync_overlay` already restarts it.

## Right-click options and All apps (`guest/launcher_menu_e2e.py`)

Proves the options menu on every kind of row of Super+Space (a Recent apps row, a menu group, a setting, a file result)
and on the All apps grid, with the real pointer (`hyprctl dispatch movecursor`, `wlrctl pointer click`) and real keys:
a right-click opens the menu at the pointer, hovering while it is open does not move the selection, a click on its padding
stays on it, a left-click elsewhere only dismisses it (nothing launches), Assign keyboard shortcut… opens Super+K asking for
keys, and Uninstall… on a grid tile goes only as far as the confirm, then Cancel (nothing is removed). Clone, boot,
`sync_overlay`, push `guest/launcher_menu_e2e.py` and `guest/obuntu_capture.py` to `datagen/`, run it with `--out shots`,
`pull` the directory, `destroy`.

## Phone companion (`guest/phone_e2e.py`)

Proves the optional phone companion with the real per-user service, the real cards and a stand-in phone in a **second
network namespace** joined to the guest by a veth pair (the phone's traffic really crosses an interface): listens only on
the chosen interface, pair from the QR, see and approve a card, "desk answered first", an access card's scopes, redacted
notifications, a password card whose value reaches the broker (openssl really encrypts with it) and is in no file, journal or
process argument/environment, Remove, `off`. Clone, boot, `sync_overlay` (restarts the shell), push `guest/phone_e2e.py`, `guest/obuntu_capture.py`, `tools/datasets/gen_ui_grounding.py` and
`overlay/etc/systemd/user/obuntu-phone.service` (the sync copies `overlay/usr` only) to `datagen/`, run `python3 datagen/phone_e2e.py --out shots`, `pull` the `--out` directory,
`destroy`. The passwordless sudo of the throwaway demo user creates and removes the namespace.

## Screen-share picker (`guest/share_picker_e2e.py`)

Proves Obuntu's own screen-share picker through the real ScreenCast portal inside a clone. A stand-in app
(`guest/share_client.py`, run as the program `sharetest`) asks to share; xdg-desktop-portal-hyprland runs
`obuntu-share-picker`, which shows the picker in the shell. The test answers with real keys (wtype) and a real
mouse drag (`guest/uinput_drag.py`, a uinput pointer, root in the clone only): screen + Remember (keyboard only),
the same app asking again (no picker), Forget, a window (first and second), a region by arrows and by drag, Esc,
and the plain-menu fallback when no shell answers. `/usr/bin/hyprland-share-picker` (the Qt picker) is made unrunnable
for the whole run, so any use of it fails. Setup: clone, boot, `sync_overlay`, run
`/usr/share/obuntu/migrations/20261216150000-share-picker-remember.sh` (writes `~/.config/hypr/xdph.conf`), push the
three guest scripts plus `obuntu_capture.py` to `datagen/`, run, `pull` its `--out`, `destroy`. The portal's own journal
output is buffered, so the test reads what the picker handed over from `$XDG_RUNTIME_DIR/obuntu/share-picker.log` and
what the portal made of it from the app's `SelectSources` / `Start` answers. (Window and region `Start` do not finish
under the VM's software renderer, so those cases stop at the portal accepting the choice.)

## Lock screen and AI control (`guest/lock_e2e.py`)

Proves, with the real hyprlock, the real shell and real keys (wtype), that the lock screen always gets the keyboard and that AI
control pauses behind it: launcher + approval card then `loginctl lock-session` and the demo user's password typed with real keys
(it unlocks, nothing re-grabs the keyboard); a keyboard layer appearing while already locked and the screensaver running when the
lock arrives; the real `obuntu-mcp --computer` over stdio answering `PAUSED: screen locked` with **nothing** reaching wtype (it is
wrapped and logged), the pill, `obuntu-computer type` refusing, and the same session working after unlock; the optional "don't lock
while an AI agent is working" (off by default). The first run against the pre-fix overlay reproduced the report: an agent's typing
went into the lock screen's password box and the owner's password was then refused. Clone, boot, `sync_overlay`, push
`guest/lock_e2e.py`, `guest/obuntu_capture.py`, `tools/datasets/gen_ui_grounding.py` to `datagen/` and the demo account's password
(from `base/base.json`, into a 0600 file in the guest), run `python3 datagen/lock_e2e.py --password-file F --out shots`, `pull`, `destroy`.

## Wave 5 full-stack E2E proof (`guest/wave5_e2e.py`)

Verifies the full Wave 5 desktop, privacy, memory, PQC, capture, packaging, malware-scan, and Co-Pilot MCP stack live inside a
throwaway clone (enforced at startup by `vm_guard`): Quickshell startup & post-exercise logs (zero QML errors and zero binding
loops), `obuntu-menu` grouped choice pills, `SpotlightHelpers.js` (unit conversion, world time, URL detection), inline Apps grid,
`obuntu-dock` right-click layer-shell menu (`obuntu-dock-menu`) and visibility/titlebars/camera state CLIs, `obuntu-expose status --json`
and lock-screen refusal, `TopBar` `BatteryHelper.js`, `PilotPanel` & `ComputerOverlay` active HUD (`HudController(mouse_free=True)`),
`obuntu-setup-gui --state`, `obuntu-open --plan --json`, CE+ `obuntu-clipboard` redaction/Luhn/ephemeral 45 s RAM TTL/RAM Taildrop inbox
and offline Tesseract OCR, `obuntu-mem status --json` & `obuntu-llm memory --json`, `obuntu-crypto` ML-KEM-768 / ML-DSA-65 / WireGuard
PSK wrap-unwrap / PQC & Kernel 7.0 GRUB/coredump hardening, RAM/clipboard-only `obuntu-capture monitor`, `obuntu-pkg plan --json`
fail-closed batch planning, `obuntu-malware` `SKIP_DIRS`/`CACHEDIR.TAG`/`is_benign_partial_error`, and `obuntu-mcp --self-test --computer`.
Clone, boot (`--cpus 2 --mem-mb 4096`), `sync-overlay`, install the Wave 5 `/etc` drop-ins into the clone, push `guest/wave5_e2e.py`,
`guest/obuntu_capture.py` and `guest/vm_guard.py` to `datagen/`, run `python3 datagen/wave5_e2e.py --out wave5-out`, then `destroy`.

## Release shell vs. this checkout

The v1.3.0 release's Quickshell config has no IPC handlers (`qs ipc show` lists nothing), so its panels
and menus can't be opened by a script. `capture` therefore syncs this checkout's `overlay/usr` into the
**clone** by default, using the same files the next release ships. It then runs the per-user steps the
newer `obuntu-session` performs (`obuntu-display write`, `obuntu-titlebars write`, corners) and
`hyprctl reload`, and restarts the shell. The base image is never changed.
`--no-sync-overlay` captures the release exactly as installed. Only app scenes get labels then.

The release's `obuntu-session` also doesn't load `~/.config/environment.d/90-obuntu-*.conf`, so its
Quickshell starts without accessibility. The capture script fixes this inside the guest:

1. sets `org.a11y.Status.IsEnabled` on the AT-SPI bus.
2. adds the accessibility variables to Hyprland's exec environment (`hyprctl keyword env`).
3. restarts the shell with `obuntu-shell-launcher` if Quickshell isn't on the bus.

## What the guest captures

`guest/obuntu_capture.py` attaches to the demo user's Hyprland session over SSH. It writes generic demo
files (Documents, Pictures, Projects) and serves four local web pages on `127.0.0.1:8765` inside the
guest. Then it steps through these states for each of N themes (`obuntu-theme-set`):

* Quickshell panels (`qs ipc call panel open ...`)
* every launcher menu in `obuntu-menu.json`
* launcher searches
* Pilot, notifications, bar settings, shortcuts and two forms
* Thunar in several folders
* a terminal
* the browser on the local pages
* a two-window layout

For each state it records:

* a `grim` screenshot (1920x1080).
* every AT-SPI element of every visible surface: role, name, states, depth, app and surface.
  `ext`/`bbox` are in **screen pixels**: the AT-SPI window-relative extents plus that surface's position
  from `hyprctl clients/layers`. Surfaces are matched by PID and size.
* `occluded`: true when the element's centre lies under a surface drawn above its own. Windows count
  as their full rectangle. Layer surfaces count only as the union of their own elements, because
  Quickshell uses transparent full-screen layers. Occluded elements get `showing: false`, so they are
  never used as targets.

Screens that look the same as the theme's baseline (the panel didn't open) are dropped and listed in
`captures.json` under `skipped`.

## Tests

```bash
python3 tools/vm/tests/test_obuntu_vm.py        # no VM, no QEMU, no display, no network
python3 tools/datasets/tests/test_generators.py
```
