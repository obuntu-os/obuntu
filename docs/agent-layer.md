# Obuntu agent layer (Tested, off by default)

The agent layer lets AI agents work with the desktop at every level (windows, widgets, the
browser, the VM host) without each agent re-discovering the screen from scratch. It is
optional (status: **Tested**, 2026-12-17: unit tests and live KVM VM E2E proof `tools/vm/guest/agent_layer_e2e.py` pass 35/35): with it off, Obuntu behaves exactly as before and Computer Pilot uses its direct path.

```
obuntu-agent-layer status        # what is on
obuntu-agent-layer on            # daemon + toolkit accessibility, this user only
obuntu-agent-layer off           # puts back exactly what "on" changed
sudo obuntu-agent-layer uinput on|off   # optional, separate: /dev/uinput for the obuntu-agent group
```

There is no AI Hub row yet: the AI Hub file depends on shared controls that are being reworked,
so the switch ships as a CLI only for now.

## Architecture

| Layer | Source | In obuntu-agentd |
|---|---|---|
| Spatial | Hyprland IPC (`.socket.sock` requests, `.socket2.sock` events) | window/monitor/workspace list kept current from events (open, close, move, focus, workspace, title); geometry re-read with one `j/clients` when older than 250 ms |
| Semantic | AT-SPI2 (GTK, Qt, Chromium/Electron, LibreOffice...) | focused window's elements cached; `children-changed`, `state-changed`, `focus`, `text-changed`, `property-change:accessible-name`, and `bounds-changed` events mark it dirty; re-walked in the background with Pilot's own walker (Rust `waypilot-core`, Python fallback) |
| Semantic (browser) | Chrome DevTools Protocol | unchanged: Pilot's `browser_cdp.py` in the client, only when browser control is on |
| Stitching | both | elements are stored relative to their window and stitched to global coordinates with the window's *current* origin, so moving a window never needs a new walk; a resize does |

Actions go, in order of preference, through AT-SPI `DoAction` / `EditableText` (by element ref),
Hyprland dispatchers (focus and window management only, from an allowlist), and only then
Pilot's existing virtual-input fallback (Wayland virtual pointer/keyboard), which stays in the
client. The daemon never injects input.

### Protocol

`$XDG_RUNTIME_DIR/obuntu/agentd.sock`, mode 0600 in a 0700 directory, peer uid checked with
`SO_PEERCRED`. One JSON object per line: `{"id": 1, "method": "...", "params": {...}}`.

| Method | Params | Answer |
|---|---|---|
| `ping` | | `{"ok": true, "proto": 1}` |
| `status` | | pid, RSS, back-off level, PSI, counts (never titles or text) |
| `snapshot` | `elements` (true), `max_elements` (65), `redact` (true), `fresh`, `cursor` | `monitors`, `windows`, `active`, `active_workspace`, `cursor`, `elements` (focused window, global coords), `elements_age_ms`, `elements_stale` |
| `elements` | `window` (`active` or an address), `max_elements`, `fresh` | that window's elements |
| `act` | `op`: `invoke` / `set_text` / `focus` with `ref`; `focus` with `window`; `dispatch` with `dispatcher`, `arg` | `{"ok", "method", "msg"}`; refs from an older tree answer `stale` |
| `wait_for` | `condition`, `within` (s, max 60) | answers as soon as the condition holds (event-driven), else `{"ok": false, "error": "timeout"}` |

Conditions: `{"window": {"class"|"address"|"workspace"|"title_contains": ...}, "state": "exists"|"gone"|"focused"}`,
`{"element": {"name"|"name_contains"|"role"|"focused"|"editable": ...}, "state": "exists"|"gone"}`
(focused window, judged only on a fresh tree), `{"workspace": "2"}`.

From a shell: `obuntu-agentd call snapshot '{"max_elements": 20}'`.

Pilot uses it automatically: `perception.observe_desktop()` takes one `snapshot` instead of a
Hyprland round and a full AT-SPI walk; elements carry a daemon ref, so
`atspi_invoke_click`/`atspi_set_text` act through `act`; `focus_window` waits with `wait_for`
instead of polling. If the daemon is off, unreachable or errors, each of these falls back to
the direct path.

### Safety

- Acts are refused while Pilot's stop (abort) or pause flag is set, and when
  `[computer].enabled = false` in `/etc/obuntu/ai-policy.toml`. `[computer].agent_layer = false`
  stops `obuntu-agent-layer on`.
- Password fields: never `set_text`, value always `<HIDDEN_PASSWORD>`.
- Quickshell (HUD, confirmation dialogs) is excluded from every walk, as in Pilot.
- Dispatchers: `focuswindow workspace movetoworkspace movetoworkspacesilent togglefloating
  fullscreen focusmonitor movefocus cyclenext swapnext centerwindow pin resizeactive moveactive
  togglespecialworkspace`, arguments limited to `[A-Za-z0-9_:.,+- ]`. No `exec`, `pass`,
  `sendshortcut`, `global`, `exit`, `killactive`.
- The systemd unit allows only `AF_UNIX` and `AF_VSOCK` sockets (`RestrictAddressFamilies`): no TCP or UDP.

## Measured (this laptop, Hyprland 0.53.3, read-only, nothing clicked or typed)

Cold path = what Pilot does per observation today (`get_hyprland_context()` + `collect_atspi_elements()`
via `waypilot-core atspi-walk`). The windows open during the run exposed **no** AT-SPI elements
(Electron/Chromium apps with accessibility off), so the cold number is the fixed floor of a walk
(registry enumeration + one process spawn); real trees cost more, the daemon's cost does not grow with them.

| | median | p90 |
|---|---|---|
| Cold: Hyprland context + AT-SPI walk | 22.9 ms | 24.7 ms |
| (of which Hyprland context) | 1.5 ms | 1.7 ms |
| obuntu-agentd `snapshot`, back-to-back (cache hit) | 0.55 ms | 0.92 ms |
| obuntu-agentd `snapshot`, 300 ms apart (re-reads `j/clients`) | 2.4 ms | 2.9 ms |
| obuntu-agentd `snapshot` serving 65 cached elements (synthetic tree, PII-redacted) | 1.9 ms | 2.2 ms |

Daemon RSS: 36-37 MB bare metal, ~43 MB (44000 kB) inside the KVM VM after 35 live AT-SPI2 walks (Python + PyGObject/libatspi ~27 MB, Pilot's perception module ~7 MB).
Idle CPU: 20 ms over 30 s bare metal (~0.07 %); 0.0 ms over 5 s in the live VM (it sleeps in the GLib loop and reads PSI every 2 s).

### Live event-driven VM proof (`tools/vm/guest/agent_layer_e2e.py`)

Verified end-to-end in a throwaway KVM VM (4 vCPUs, 4 GiB RAM, Hyprland 0.53.3, real GTK3 windows on AT-SPI2 with `waypilot-core atspi-walk`, 35/35 checks passing):

- **Lifecycle & socket security**: `obuntu-agent-layer on` enables and starts `obuntu-agentd.service`, creates `$XDG_RUNTIME_DIR/obuntu/agentd.sock` (`0600` in a `0700` dir), answers `ping` and `status`, sets `toolkit-accessibility` + `60-obuntu-agent-layer.conf`, and `obuntu-agent-layer off` cleanly stops the daemon and restores every change.
- **Live Hyprland IPC events**: opening, focusing, retitling (`windowtitlev2`), moving floating windows (window-relative global coordinate stitching without re-walking AT-SPI2), and closing windows keep `snapshot` current with zero stale entries.
- **Live AT-SPI2 events & redaction**: real buttons, text entries, and password entries resolve with accurate global coordinates; password fields stay redacted to `<HIDDEN_PASSWORD>` in `snapshot`/`elements`/`status`/journal and refuse `set_text`/`invoke`; remote views hide titles/values and omit `atspi_ref`; dynamic widget creation, removal, and label changes trigger live event-driven re-walks and `wait_for` wakeups without polling.
- **Actions & safety gates**: `act` invokes real GTK button handlers and `set_text` via AT-SPI2, rejects stale refs from prior tree generations, enforces the Hyprland dispatcher allowlist (refusing `exec`, `pass`, `sendshortcut`, `exit`, `killactive`, and argument injection), and refuses all actions when Pilot's abort or pause flag is set.

| Live VM (real GTK3 accessible tree, Hyprland 0.53.3) | median | p90 |
|---|---|---|
| Cold: `get_hyprland_context()` + `collect_atspi_elements()` (n=20) | 27.2 ms | 50.2 ms |
| (of which Hyprland context / AT-SPI walk) | 5.4 ms / 22.0 ms | 17.2 ms / 31.6 ms |
| obuntu-agentd `snapshot`, back-to-back cache hit (n=30) | 0.51 ms | 0.90 ms |
| obuntu-agentd `snapshot`, 300 ms apart (re-reads `j/clients`, n=10) | 9.3 ms | 11.9 ms |
| Event-driven `wait_for` (window focus switch, n=5) | 12.0 ms | 25.8 ms |
| Event-driven `wait_for` (AT-SPI2 element added, n=5) | 72.8 ms | 90.3 ms |
| Event-driven `wait_for` (AT-SPI2 element removed, n=5) | 72.5 ms | 84.7 ms |
| Live AT-SPI2 walk average inside daemon (35 walks, 612 AT-SPI2 events) | 16.4 ms | — |

## Trade-offs

**Performance.** With the layer on, apps keep their accessibility bridges active. GTK and Qt
cost little; Chromium/Electron with accessibility on build a renderer accessibility tree, which
costs extra memory and CPU on large, DOM-heavy pages (not measured here). Event listeners
make every accessible app send events over the a11y D-Bus; the daemon only acts on events from
the focused window's process and re-walks at most every 400 ms (throttled, not debounced, so a
stream of events cannot starve it). Under load it backs off using PSI (`/proc/pressure`):

| Level | When (avg10) | Effect |
|---|---|---|
| 0 | otherwise | background re-walks after events |
| 1 | cpu some >= 40 %, io some >= 40 % or memory some >= 20 % | no background walks (on demand and `wait_for` only, 300 ms throttle) |
| 2 | cpu some >= 75 %, io full >= 40 % or memory full >= 10 % | also: max 40 elements, half the walk budget, and a cache under 5 s old is served (`elements_stale: true`) instead of walking |

`obuntu-agent.slice` (CPUWeight=25, IOWeight=25) holds the daemon and is meant for local model
servers too (`systemd-run --user --slice=obuntu-agent.slice ...`): under contention the desktop
gets about four times their CPU and I/O; when idle they can still use every core.

**Privacy.** Accessibility exposes what is on screen (window titles, labels, field contents) to
any process of the same user on the a11y bus; that is true of any desktop with a screen reader
on. The daemon adds: a 0600 socket for the same uid only; text kept in memory only (never written,
never logged: logs carry counts, timings and event kinds); PII redaction (emails, keys, tokens...)
on by default for every answer; remote callers (vsock, `obuntu-agentd call --remote`, the Gym's
ssh fallback) get window titles and field values replaced with `[hidden]` and no AT-SPI object
paths. The daemon never reads the clipboard or the Pilot audit log and never takes screenshots
(Pilot's own screenshot/OCR tiers are unchanged and stay in the client).

## Toolkit accessibility switches

`on` changes, for this user only, and `off` reverts:

- `gsettings org.gnome.desktop.interface toolkit-accessibility true` (old value saved; restored
  only if it was `false` and is still `true`).
- `~/.config/environment.d/60-obuntu-agent-layer.conf` with `QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1`
  and `ACCESSIBILITY_ENABLED=1` (Chromium/Electron honour the latter), plus the same in the
  systemd user manager's environment. Apps launched from Hyprland pick it up after the next login.
  A file of that name that obuntu-agent-layer did not write is left alone.
- Chromium-family browsers (Brave, Chromium, Chrome, Vivaldi): a per-user launcher override in
  `~/.local/share/applications/<browser>.desktop`, marked as written by obuntu-agent-layer, whose
  `Exec` lines run the installed command as `env ACCESSIBILITY_ENABLED=1 <cmd> --force-renderer-accessibility`.
  It applies from the next browser start. A launcher of that name that the person wrote is left alone;
  `off` removes only the marked files.

  Why: `ACCESSIBILITY_ENABLED=1` alone does not put a page on the AT-SPI bus. Measured in the Gym VM
  (Brave, the mock Chat page, 2026-12-22): 0 page elements with the variable alone, 0 after switching
  `org.a11y.Status IsEnabled` / `ScreenReaderEnabled` on a running browser, 58-61 with the variable
  plus `--force-renderer-accessibility` (links, fields and buttons with exact boxes). Hyprland started
  outside systemd does not pass `environment.d` on to the apps it launches, hence `env` in the line.
  Browser resident memory was the same (about 1.06 GB both ways on that page).

## VM link (UNTESTED on a real VM)

For out-of-band work the Gym runs Obuntu in QEMU. `tools/gym/gym.py run --vsock [--vsock-port N]`
adds `-device vhost-vsock-pci,guest-cid=<random>` (allowed by `obuntu_vm.check_isolation` only in
exactly that form), starts the guest's `obuntu-agentd.service` with `OBUNTU_AGENTD_VSOCK_PORT`
(default 7351), and talks to it from the host with `tools/gym/vsock_link.AgentLink`: vsock first,
`ssh guest obuntu-agentd call ... --remote` as the fallback (and the only path when the host has
no rw on `/dev/vhost-vsock`). In the guest, `--vsock-port` refuses to listen unless
`systemd-detect-virt --vm` says it is a VM, and accepts only the host (CID 2). Covered by unit
tests with fakes; never booted (needs the kvm group).

## uinput (optional, root)

`sudo obuntu-agent-layer uinput on` creates the `obuntu-agent` system group and installs
`/etc/udev/rules.d/70-obuntu-agent-uinput.rules` (from `/usr/share/obuntu/agent-layer/`), which
gives that group rw on `/dev/uinput` through an ACL (needs `setfacl`, package `acl`). The node
keeps its owner, group and mode; it is never world-writable and nobody is added to the group.
Pilot's actuator does not use uinput; this is for tools that only speak uinput.

## Kernel ideas (proposals only, nothing shipped)

No custom kernel, no modules. Ideas worth prototyping later:

- **sched_ext** (Linux 6.12+): a BPF scheduler (e.g. derived from `scx_lavd`) that treats the
  focused window's PID tree as latency-critical, fed by agentd's focus events through a BPF map,
  and gives `obuntu-agent.slice` throughput-only treatment. Today's cgroup weights get most of the
  benefit without BPF.
- **PSI triggers** instead of 2 s polling: `poll()` on `/proc/pressure/cpu` with a written
  threshold (unprivileged windows must be multiples of 2 s), and per-cgroup `cpu.pressure` for the
  agent slice to back off on its own contention only.
- **eBPF observability for agents**: read-only tracepoints (sched_switch, block latency, page
  faults) summarised per window PID, so an agent can say "this app is stuck on I/O" without
  screenshots. Needs CAP_BPF; would ship as a separate root helper with a narrow socket API.
- **AT-SPI event cost**: an in-kernel or D-Bus-broker-level filter so apps only emit a11y
  events when a listener cares about that app (today every listener makes every app chatty).
