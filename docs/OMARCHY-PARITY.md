# Obuntu and Omarchy: what matches, what is different, what is missing

Omarchy is the opinionated Arch + Hyprland setup that Obuntu's desktop took its cues from. The owner's brief was
"at least everything Omarchy has, vastly improved, as a GUI and never a terminal". This page is the honest list.
It is based on Omarchy's public feature list as we understand it; it is a comparison, not a certification.
The Status column is generated from [`feature-status.json`](feature-status.json) (`make feature-status`), so it cannot drift from the status page.

## Matches (Obuntu has an equivalent)

| Omarchy has | Obuntu has | Status |
|---|---|---|
| One launcher and one menu for everything | `Super+Space` command menu in nine job groups, with search across every group, calculator and file search | <!--fs:launcher-->Tested |
| Menu grouped by verbs (Trigger, Setup, Install, Remove, Update, System) | Grouped by job instead (Apps, Connect, Look & feel, AI & voice, Capture, Devices, Privacy & security, System, Help) with toggles that show their state | <!--fs:menu-job-groups-->Tested |
| Key-binding cheat sheet | `Super+K` panel: search, and change, turn off or reset any shortcut with a clash check | <!--fs:shortcuts-editor-->Tested |
| Many themes, theme from a Git repo, hot reload | 25 themes + 10 wallpapers, install a theme from Git, one switch recolours everything | <!--fs:themes-->Tested |
| Install a theme from Git | Menu: Look & feel › More themes | <!--fs:theme-install-git-->Tested |
| Background changed without changing the theme | Wallpaper picker, separate from theme colours | <!--fs:wallpaper-picker-->Tested |
| Fonts, icon theme, window corners | Pickers in Look & feel | <!--fs:font-picker-->Tested |
| Icon theme | Icon theme picker | <!--fs:icon-theme-picker-->Tested |
| Rounded or square window corners | Window corners option | <!--fs:window-corners-->Tested |
| Night light | Night light in Look & feel | <!--fs:night-light-->Tested |
| Do-not-disturb and notification history | Notification centre with history and do not disturb | <!--fs:notification-history-->Tested |
| Top bar on/off | Top bar settings and auto-hide | <!--fs:bar-settings-->Tested |
| Screensaver | Obuntu screensaver (off by default) | <!--fs:screensaver-->Tested |
| Screenshot with annotation: region, window, screen | Capture menu, `Print` snips an area, `Ctrl+Shift+Print` opens Capture | <!--fs:capture-->Tested |
| Smart region capture | Frozen screen, window-aware area selection | <!--fs:capture-smart-region-->Tested |
| Hardware-accelerated screen recording | `wf-recorder` with hardware encoders where they exist | <!--fs:hw-screen-recording-->Tested |
| Pop a window out (float + pin) | Pop out this window | <!--fs:window-pop-out-->Tested |
| Cycle the window layout | Next window layout | <!--fs:layout-cycle-->Tested |
| Window groups (tabbed) | Window groups | <!--fs:window-groups-->Tested |
| Magnifier / zoom | Magnifier | <!--fs:magnifier-->Tested |
| Touchpad gestures | Touchpad gestures | <!--fs:touchpad-gestures-->Tested |
| Universal copy and paste | Universal copy and paste | <!--fs:universal-copy-paste-->Tested |
| Web apps for sites, TUIs as launcher entries | Make a web app; terminal apps in the launcher | <!--fs:web-apps-->Tested |
| TUI apps in the launcher | Show terminal apps in the launcher | <!--fs:tui-launchers-->Tested |
| Install dev environments, databases, AI tools, editors | Install groups (Developer tools, AI coding tools, Code editors, Programming languages) | <!--fs:dev-tools-->Tested |
| mise for language runtimes | Mise runtime manager | <!--fs:dev-runtimes-mise-->Tested |
| Databases in containers | Rootless Podman databases | <!--fs:test-databases-->Tested |
| Remove preinstalled apps and web apps | Remove apps (checklist) | <!--fs:remove-preinstalled-->Tested |
| Update channel and migrations | Kernel and update channel; one-off migrations that run once per user | <!--fs:kernel-channel-->Tested |
| Migrations for existing installs | Migrations | <!--fs:migrations-->Tested |
| Restart a misbehaving part (sound, Wi-Fi, Bluetooth, bar) | Restart a part | <!--fs:restart-helpers-->Tested |
| Hibernate set-up | Set up hibernation / status / turn off | <!--fs:hibernate-->Tested |
| Hybrid graphics mode | Graphics mode (hybrid / NVIDIA / built-in) | <!--fs:gpu-mode-->Tested |
| Input methods, regional formats | Input method and Formats | <!--fs:input-method-->Tested |
| Regional formats | Formats (dates, numbers, currency, paper, units) | <!--fs:region-formats-->Tested |
| Wi-Fi tools (QR, captive portal) | Wi-Fi QR code, hotel / café sign-in page | <!--fs:wifi-tools-->Tested |
| Network settings | One Network panel (Wi-Fi, VPN, Tailscale, Wired) and a Network settings app (IP, DNS, proxy, hotspot) | <!--fs:network-panel-->Tested |
| File manager with remote shares | Native Rust/GPUI **Flea** (`obuntu-flea`, default; classic Thunar selectable during install or anytime) with Quick Look, live theme sync, archive extraction, `smb://`, `sftp://`, `davs://` shares, and Tailscale peers in the sidebar | <!--fs:thunar-remote-->Tested |
| Tailscale and file sharing | Tailscale, built-in `flea.tailscale` (Taildrop), `flea.localsend`, QR code sharing, and SMB / SFTP / SSH in Flea | <!--fs:share-taildrop-->Tested |
| LocalSend-style LAN sharing | Built-in `flea.localsend` in Flea (`obuntu-flea`), alongside `flea.tailscale` (Taildrop), QR code sharing, and SMB / SFTP | <!--fs:thunar-remote-->Tested |
| SSH key to GitHub | Put your SSH key on GitHub | <!--fs:ssh-github-->Tested |
| Fingerprint and FIDO2 sign-in | Menu entries under Privacy & security › Sign-in methods | Not tracked as a feature: treat as Experimental |
| Full-disk encryption | LUKS2 on LVM at install | <!--fs:disk-encryption-->Tested |
| Lock before sleep | Lock before sleep | <!--fs:lock-before-sleep-->Tested |
| Keyring and PIN prompts that don't get lost | Keyring and PIN prompts float centred and keep focus | <!--fs:keyring-prompts-->Tested |
| Camera on/off | Camera privacy switch | <!--fs:camera-privacy-->Tested |
| Keyboard backlight and fine brightness | Keyboard backlight slider; 1% brightness steps | <!--fs:kbd-backlight-->Tested |
| Laptop hardware quirks | Hardware-specific fixes | <!--fs:laptop-hardware-->Tested |
| Display scaling and monitors | Displays & scaling app | <!--fs:display-settings-->Tested |
| Default apps | Default apps & browser form (can also install a browser you pick) | <!--fs:default-apps-->Tested |
| Dark / light switch | Dark / light mode that remembers your previous theme | <!--fs:appearance-mode-->Tested |

## Where Obuntu goes further

Built-in AI (AI Hub with usage limits and several accounts, Pilot computer control, voice with hands-free listening and voice profiles),
a signed organisation policy and directory join, Secure Boot set-up, a typed agent API, a keyboard-accessible Quickshell UI with a form for every setting,
and genuine Ubuntu 26.04 LTS underneath so vulnerability scanners and Ubuntu security notices work as normal.

## Not matched, and why

| Omarchy has | Obuntu | Status | Why |
|---|---|---|---|
| Btrfs snapshots you can boot into (Snapper + Limine) | Optional Btrfs + Snapper bootable GRUB snapshots, plus config rollback and Obuntu's own receipts | <!--fs:rollback-->Tested | Optional at install: 'Btrfs with snapshots' (ext4 stays the default). Snapper snapshots before and after apt, bootable from the GRUB menu (read-only, changes in memory), and obuntu-recovery os-rollback to keep one |
| A rolling Arch base and the AUR | Ubuntu 26.04 LTS with signed apt and Obuntu's own update jobs | By design | Obuntu is genuine Ubuntu, so scanners and security notices work as normal |
| Arch package tools in the menu | `apt`, Flatpak, Snap and AppImage entries | By design | Different distribution |

Anything missing from this list that you expect from Omarchy: please open an issue.
