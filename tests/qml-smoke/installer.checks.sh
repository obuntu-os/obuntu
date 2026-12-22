# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after installer.steps ran; uses ipc/expect helpers.
ST() { ipc setup state | python3 -c 'import json,sys; s=sys.stdin.read().strip(); print(json.loads(s) if s.startswith("\"") else s)'; }
CH() { ipc setup choicesJson | python3 -c 'import json,sys; s=sys.stdin.read().strip(); print(json.loads(s) if s.startswith("\"") else s)'; }
jget() { python3 -c 'import json,sys
d = json.loads(sys.stdin.read())
cur = d
for part in sys.argv[1].split("."):
    cur = cur[part]
print(json.dumps(cur) if isinstance(cur, (list, dict)) else cur)' "$1"; }

# 1. Post-Install Customizer mode (5 steps, skips Disk & Account)
ipc setup setMode customize >/dev/null; sleep 0.6
expect "customizer mode has 5 steps (skips Disk & Account)" [ "$(ST | jget stepCount)" = "5" ]
expect "themes loaded dynamically from overlay/usr/share/obuntu/themes" [ "$(ST | jget themesCount)" -ge 15 ]

# 2. Bare profile keeps ALL optional modules OFF
ipc setup setProfile bare >/dev/null; sleep 0.3
expect "Bare profile turns phone_companion off" [ "$(CH | jget modules.phone_companion)" = "False" ]
expect "Bare profile turns android_apps off" [ "$(CH | jget modules.android_apps)" = "False" ]
expect "Bare profile turns windows_apps off" [ "$(CH | jget modules.windows_apps)" = "False" ]
expect "Bare profile keeps antivirus off" [ "$(CH | jget modules.antivirus)" = "off" ]

# 3. Custom selections across every step
ipc setup setProfile custom >/dev/null
ipc setup setLayout master >/dev/null
ipc setup setTheme tokyo-night >/dev/null
ipc setup setDock spacedock >/dev/null
ipc setup setBar minimal >/dev/null
ipc setup setFileManager thunar >/dev/null
ipc setup setBrowser brave >/dev/null
ipc setup setModule phone_companion true >/dev/null
ipc setup setModule android_apps true >/dev/null
ipc setup setAntivirus light >/dev/null
ipc setup step 4 >/dev/null; sleep 0.5

choices_out="$(CH)"
expect "choicesJson emits window_layout=master" [ "$(jget window_layout <<<"$choices_out")" = "master" ]
expect "choicesJson emits theme=tokyo-night" [ "$(jget theme <<<"$choices_out")" = "tokyo-night" ]
expect "choicesJson emits file_manager=thunar" [ "$(jget file_manager <<<"$choices_out")" = "thunar" ]
expect "choicesJson emits browser=brave" [ "$(jget browser <<<"$choices_out")" = "brave" ]
expect "choicesJson emits phone_companion=true" [ "$(jget modules.phone_companion <<<"$choices_out")" = "True" ]
expect "choicesJson emits android_apps=true" [ "$(jget modules.android_apps <<<"$choices_out")" = "True" ]
expect "choicesJson emits antivirus=light" [ "$(jget modules.antivirus <<<"$choices_out")" = "light" ]

# 4. Dry-run apply in Customizer mode succeeds cleanly
ipc setup apply >/dev/null; sleep 1.0
expect "customizer dry-run apply succeeds" [ "$(ST | jget statusKind)" = "ok" ]

# 5. ISO Install mode (6 steps, includes Disk & Account)
ipc setup setMode install >/dev/null; sleep 0.6
expect "install mode has 6 steps" [ "$(ST | jget stepCount)" = "6" ]
ipc setup step 4 >/dev/null; sleep 0.4
expect "step 4 in install mode is Disk & Account" [ "$(ST | jget stepId)" = "disk" ]
ipc setup setInstallField disk /dev/fakedisk0 >/dev/null
# This made-up drive can't be shared, so asking for "alongside" must stay on erase (which needs ERASE typed)
ipc setup setInstallField install_mode alongside >/dev/null
expect "alongside is refused on a drive that can't be shared" [ "$(CH | jget install.install_mode)" = "erase" ]
ipc setup setInstallField filesystem btrfs >/dev/null
ipc setup setInstallField encrypt true >/dev/null
ipc setup setInstallField realname "Ada Lovelace" >/dev/null
ipc setup setInstallField username ada >/dev/null
ipc setup setInstallField hostname obuntu-lab >/dev/null
ipc setup setInstallField password secretpass >/dev/null
ipc setup setInstallField keyboard gb >/dev/null
ipc setup setInstallField timezone Europe/London >/dev/null
ipc setup setInstallField wifi_iface wlan0 >/dev/null
ipc setup setInstallField wifi_ssid ObuntuLab >/dev/null
ipc setup step 5 >/dev/null; sleep 0.4
expect "step 5 in install mode is Review & Install" [ "$(ST | jget stepId)" = "review" ]

inst_choices="$(CH)"
expect "install choicesJson emits install.disk" [ "$(jget install.disk <<<"$inst_choices")" = "/dev/fakedisk0" ]
expect "install choicesJson emits install.filesystem=btrfs" [ "$(jget install.filesystem <<<"$inst_choices")" = "btrfs" ]
expect "install choicesJson emits install.username=ada" [ "$(jget install.username <<<"$inst_choices")" = "ada" ]
expect "install choicesJson emits install.wifi_ssid=ObuntuLab" [ "$(jget install.wifi_ssid <<<"$inst_choices")" = "ObuntuLab" ]

# 6. Accessibility tree check via UiDescribe
uid="$(ipc ui describe)"
expect "UiDescribe exposes SetupWizard controls" grep -q '"name":"Obuntu Setup"' <<<"$uid"
expect "UiDescribe exposes disk wipe warning in install review" grep -q 'PERMANENTLY ERASED' <<<"$uid"

# 7. Erasing a drive with Windows on it: the box names Windows and says why it can't be kept
ipc setup setInstallField disk /dev/fakewin >/dev/null; sleep 0.4
uid="$(ipc ui describe)"
expect "erase box names Windows" grep -q 'INCLUDING WINDOWS' <<<"$uid"
expect "erase box says why Windows can't be kept" grep -q "can't be kept as things are. In Windows, open Disk" <<<"$uid"
