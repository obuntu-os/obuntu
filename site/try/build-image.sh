#!/usr/bin/env bash
# Build the "try it in your browser" image: genuine Ubuntu 26.04.1 (arm64,
# Canonical's ubuntu-base) with the Obuntu command-line overlay, packed as a
# compressed erofs file system labelled kwroot so unkernel (Linux compiled to WebAssembly)
# can boot it in a browser tab.
#
#   site/try/build-image.sh            -> build/try/obuntu.erofs
#   DESKTOP=1 site/try/build-image.sh  -> build/try/obuntu-desktop.erofs
#
# Packages are unpacked with dpkg-deb inside an
# amd64 Ubuntu container (root, so ownership and setuid bits are right) and
# registered in dpkg's status file (DESKTOP=1 then runs ldconfig and fc-cache
# under qemu-user). The unkernel init glue (kw-init and
# friends, GPL-2.0-or-later) is taken from a pinned unkernel commit.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${OUT_DIR:-${ROOT_DIR}/build/try}"
CACHE="${ROOT_DIR}/build/try-cache"

UBUNTU_BASE_URL="https://cdimage.ubuntu.com/ubuntu-base/releases/26.04/release/ubuntu-base-26.04.1-base-arm64.tar.gz"
UBUNTU_BASE_SHA256="5a1906794ced63a71a8119c3f211ef5f0bbe0a243001b4bbd41fdf80c5b219fd"
UNKERNEL_REPO="https://github.com/pithings/unkernel.git"
UNKERNEL_COMMIT="294f21348e98458a950cb2638f836e27114c7e22"
# Small on purpose: the browser fetches only what it reads, but every
# package is more to download. python3 runs obuntu-diag and obuntu-mcp.
EXTRA_PACKAGES="${EXTRA_PACKAGES:-python3 sudo procps less nano jq}"
IMAGE="${IMAGE:-obuntu}"
# DESKTOP=1 adds the real Obuntu desktop (Hyprland, Quickshell, Foot) for
# unkernel's virtio-gpu display: Mesa renders through the page's WebGL2.
DESKTOP="${DESKTOP:-0}"
if [ "$DESKTOP" = 1 ]; then
  IMAGE="${IMAGE/#obuntu/obuntu-desktop}"
  EXTRA_PACKAGES="$EXTRA_PACKAGES hyprland hyprpaper foot quickshell qt6-wayland qml6-module-qtquick-layouts
    qml6-module-qtquick-controls qml6-module-qtquick-shapes qml6-module-qtqml-workerscript qml6-module-qtquick-window
    libegl-mesa0 libgles2 libgl1-mesa-dri libgbm1 dbus dbus-user-session fontconfig fonts-inter fonts-jetbrains-mono fonts-noto-color-emoji
    btop fastfetch starship bash-completion libglib2.0-bin wl-clipboard libnotify-bin
    librsvg2-bin librsvg2-common mako-notifier thunar adwaita-icon-theme shared-mime-info"
fi
UPSTREAM_APT="https://obuntu.dev"

mkdir -p "$OUT_DIR" "$CACHE"

tarball="$CACHE/$(basename "$UBUNTU_BASE_URL")"
if ! echo "$UBUNTU_BASE_SHA256  $tarball" | sha256sum -c --status 2>/dev/null; then
  curl -fL --retry 3 -o "$tarball" "$UBUNTU_BASE_URL"
  echo "$UBUNTU_BASE_SHA256  $tarball" | sha256sum -c -
fi

uk="$CACHE/unkernel"
if [ "$(git -C "$uk" rev-parse HEAD 2>/dev/null || true)" != "$UNKERNEL_COMMIT" ]; then
  rm -rf "$uk"
  git init -q "$uk"
  git -C "$uk" fetch -q --depth 1 "$UNKERNEL_REPO" "$UNKERNEL_COMMIT"
  git -C "$uk" checkout -q FETCH_HEAD
fi

# unkernel's own image tools (mkfs.erofs patched to put chosen files first), built from its pinned sources with Zig.
if [ -z "${ZIG:-}" ] && ! command -v zig >/dev/null 2>&1; then
  [ -x "$CACHE/zig-venv/bin/python" ] || python3 -m venv "$CACHE/zig-venv"
  "$CACHE/zig-venv/bin/pip" -q install "ziglang==0.16.0"
  printf '#!/bin/sh\nexec "%s" -m ziglang "$@"\n' "$CACHE/zig-venv/bin/python" > "$CACHE/zig"
  chmod +x "$CACHE/zig"
  export ZIG="$CACHE/zig"
fi
EROFS_BIN="$("$uk/guest/tools/erofs-utils.sh" | tail -1)"

LOCAL_REPO_ARGS=()
if [ -f "$ROOT_DIR/build/apt-repo/dists/resolute/main/binary-arm64/Packages" ] && \
   grep -q "^Package: quickshell$" "$ROOT_DIR/build/apt-repo/dists/resolute/main/binary-arm64/Packages"; then
  LOCAL_REPO_ARGS=(-v "$ROOT_DIR/build/apt-repo:/in/local-repo:ro")
fi

docker run --rm --platform linux/amd64 \
  "${LOCAL_REPO_ARGS[@]}" \
  -v "$tarball:/in/base.tar.gz:ro" \
  -v "$uk/guest/distro/debian/rootfs:/in/kw:ro" \
  -v "$ROOT_DIR/overlay:/in/overlay:ro" \
  -v "$ROOT_DIR/site/try/guest:/in/guest:ro" \
  -v "$ROOT_DIR/site/try:/in/try:ro" -v "$EROFS_BIN:/in/erofs:ro" \
  -v "$OUT_DIR:/out" \
  -e EXTRA_PACKAGES="$EXTRA_PACKAGES" -e IMAGE="$IMAGE" -e DESKTOP="$DESKTOP" -e UPSTREAM_APT="$UPSTREAM_APT" \
  -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
  ubuntu:26.04 bash -euo pipefail -c '
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq && apt-get install -y -qq --no-install-recommends ca-certificates python3 curl $( [ "$DESKTOP" = 1 ] && echo "qemu-user librsvg2-bin" ) >/dev/null

R=/stage
mkdir -p $R && tar -xzf /in/base.tar.gz -C $R

# --- extra packages: resolve against the arm64 root, unpack, register -------
A=(-o Dir=$R -o APT::Architecture=arm64 -o "APT::Architectures::=arm64" -o Debug::NoLocking=1
   -o Dir::State::status=$R/var/lib/dpkg/status -o APT::Sandbox::User=root)
if [ "$DESKTOP" = 1 ]; then
  # Prefer freshly built local multi-arch APT repo (CI/PR builds) when arm64 quickshell is present
  mkdir -p $R/etc/apt/keyrings
  if [ -f /in/local-repo/obuntu-archive-keyring.gpg ]; then
    cp /in/local-repo/obuntu-archive-keyring.gpg $R/etc/apt/keyrings/obuntu-archive-keyring.gpg
    # copy:, not file: ... apt never copies packages from a file: source into its archive, which is all we unpack below
    printf "Types: deb\nURIs: copy:/in/local-repo\nSuites: resolute\nComponents: main\nSigned-By: %s\n" \
      $R/etc/apt/keyrings/obuntu-archive-keyring.gpg > $R/etc/apt/sources.list.d/obuntu-upstream.sources
  else
    curl -fsSL "$UPSTREAM_APT/obuntu-archive-keyring.gpg" -o $R/etc/apt/keyrings/obuntu-archive-keyring.gpg
    printf "Types: deb\nURIs: %s\nSuites: resolute\nComponents: main\nSigned-By: %s\n" "$UPSTREAM_APT" \
      $R/etc/apt/keyrings/obuntu-archive-keyring.gpg > $R/etc/apt/sources.list.d/obuntu-upstream.sources
  fi
fi
apt-get "${A[@]}" -qq update
apt-get "${A[@]}" -y -qq --download-only --no-install-recommends install $EXTRA_PACKAGES
python3 - "$R" <<"PY"
import glob, os, subprocess, sys
R = sys.argv[1]
status = os.path.join(R, "var/lib/dpkg/status")
for deb in sorted(glob.glob(f"{R}/var/cache/apt/archives/*.deb")):
    subprocess.run(["dpkg-deb", "-x", deb, R], check=True)
    ctrl = subprocess.run(["dpkg-deb", "-f", deb], check=True, capture_output=True, text=True).stdout.rstrip("\n")
    fields = dict(l.split(": ", 1) for l in ctrl.splitlines() if ": " in l and not l.startswith(" "))
    pkg, arch = fields["Package"], fields.get("Architecture", "all")
    lines = ctrl.splitlines()
    lines.insert(1, "Status: install ok installed")
    with open(status, "a") as f:
        f.write("\n".join(lines) + "\n\n")
    name = f"{pkg}:{arch}" if fields.get("Multi-Arch") == "same" else pkg
    files = subprocess.run(["dpkg-deb", "--fsys-tarfile", deb], check=True, capture_output=True).stdout
    listing = subprocess.run(["tar", "-t"], input=files, check=True, capture_output=True).stdout.decode()
    paths = ["/." ] + ["/" + p.lstrip("./").rstrip("/") for p in listing.splitlines() if p not in ("./", ".")]
    with open(os.path.join(R, f"var/lib/dpkg/info/{name}.list"), "w") as f:
        f.write("\n".join(paths) + "\n")
    print("unpacked", pkg)
PY
rm -rf $R/var/cache/apt/archives/*.deb $R/var/cache/apt/*.bin
for p in $EXTRA_PACKAGES; do
  grep -qx "Package: $p" $R/var/lib/dpkg/status || { echo "ERROR: $p did not get into the image" >&2; exit 1; }
done
# Ubuntu 26.04 ships sudo as sudo.ws (or sudo-rs); Ubuntu wires /usr/bin/sudo
# with alternatives in postinst, which we do not run.
if [ ! -e $R/usr/bin/sudo ]; then
  s=$(ls $R/usr/bin/sudo.ws $R/usr/lib/cargo/bin/sudo $R/usr/bin/sudo-rs 2>/dev/null | head -1 || true)
  [ -n "$s" ] && ln -s "${s#$R}" $R/usr/bin/sudo
  [ -L $R/usr/bin/sudo ] || [ -e $R/usr/bin/sudo ] || { echo "no sudo binary found" >&2; exit 1; }
fi
[ -e $R/usr/bin/python3 ] || ln -s "$(basename $(ls $R/usr/bin/python3.* | grep -E "python3\.[0-9]+$" | head -1))" $R/usr/bin/python3

# --- unkernel init glue (from the pinned unkernel Debian image) -------------
for f in usr/local/sbin/kw-init usr/local/sbin/poweroff usr/local/sbin/reboot usr/local/sbin/halt \
         usr/sbin/runlevel etc/sudoers.d/kw-user etc/profile.d/kw-prompt.sh; do
  install -D -m "$( [ -x /in/kw/$f ] && echo 755 || echo 644 )" /in/kw/$f $R/$f
done
chmod 440 $R/etc/sudoers.d/kw-user
ln -sf /usr/local/sbin/kw-init $R/sbin/init 2>/dev/null || ln -sf /usr/local/sbin/kw-init $R/usr/sbin/init
echo obuntu > $R/usr/lib/kw-distro
echo "obuntu-26.04.1-$(date -u +%Y%m%d)" > $R/usr/lib/kw-image
echo "[ -r /usr/lib/kw/shrc ] && . /usr/lib/kw/shrc" >> $R/etc/bash.bashrc

# --- the Obuntu overlay ------------------------------------------------------
cp -a /in/overlay/usr/local/bin/obuntu* $R/usr/local/bin/
cp -a /in/overlay/usr/local/lib/. $R/usr/local/lib/
mkdir -p $R/etc/obuntu $R/usr/share/obuntu
cp -a /in/overlay/etc/obuntu/. $R/etc/obuntu/
cp -a /in/overlay/usr/share/obuntu/. $R/usr/share/obuntu/
# Zero-telemetry privacy policy files (so obuntu-privacy status works live in browser)
for d in apt/preferences.d default NetworkManager/conf.d environment.d profile.d \
         brave/policies/managed chromium/policies/managed firefox/policies \
         opt/chrome/policies/managed opt/edge/policies/managed vivaldi/policies/managed; do
  if [ -d "/in/overlay/etc/$d" ]; then
    mkdir -p "$R/etc/$d"
    cp -a "/in/overlay/etc/$d/." "$R/etc/$d/"
  fi
done
cp -a /in/guest/. $R/
echo obuntu > $R/etc/hostname
printf "127.0.0.1 localhost\n127.0.1.1 obuntu\n::1 localhost ip6-localhost ip6-loopback\n" > $R/etc/hosts

if [ "$DESKTOP" = 1 ]; then
  sed -i "s#$R/etc/apt/keyrings#/etc/apt/keyrings#; s#copy:/in/local-repo#$UPSTREAM_APT#" $R/etc/apt/sources.list.d/obuntu-upstream.sources
  cp -a /in/overlay/usr/local/share/. $R/usr/local/share/
  cp -a /in/overlay/etc/fonts/. $R/etc/fonts/ 2>/dev/null || true
  cp -a /in/overlay/etc/xdg/. $R/etc/xdg/ 2>/dev/null || true
  cp -a /in/overlay/usr/local/bin/. $R/usr/local/bin/
  python3 /in/try/split-shell.py $R/usr/share/obuntu/quickshell
  # Build the default Obuntu open-tip droplet cursor themes (dark + light)
  if [ -f /in/overlay/usr/local/lib/obuntu/desktop/build-obuntu-cursor.py ]; then
    PYTHONDONTWRITEBYTECODE=1 python3 /in/overlay/usr/local/lib/obuntu/desktop/build-obuntu-cursor.py \
      --out-base $R/usr/share/icons --variant drop
    mkdir -p $R/usr/share/icons/default
    printf "[Icon Theme]\nName=Default\nComment=Obuntu Default Cursor Theme\nInherits=Obuntu-Cursor-Drop\n" > $R/usr/share/icons/default/index.theme
  fi
  # Build-time caches that postinst scripts would make, run under qemu.
  Q=$(command -v qemu-aarch64-static || command -v qemu-aarch64)
  cp "$Q" $R/qemu-aarch64
  chroot $R /qemu-aarch64 /sbin/ldconfig || true
  chroot $R /qemu-aarch64 /usr/bin/fc-cache -f >/dev/null 2>&1 || echo "fc-cache skipped" >&2
  chroot $R /qemu-aarch64 /usr/bin/glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null || true
  chroot $R /qemu-aarch64 /usr/lib/aarch64-linux-gnu/gdk-pixbuf-2.0/gdk-pixbuf-query-loaders --update-cache 2>/dev/null || true
  chroot $R /qemu-aarch64 /usr/bin/gtk-update-icon-cache -f -t /usr/share/icons/Adwaita 2>/dev/null || true
  chroot $R /qemu-aarch64 /usr/bin/update-mime-database /usr/share/mime 2>/dev/null || true
  rm -f $R/qemu-aarch64
fi

# --- the user account (uid 1000, passwordless sudo) -------------------------
echo "user:x:1000:1000:Obuntu:/home/user:/bin/bash" >> $R/etc/passwd
echo "user:x:1000:" >> $R/etc/group
echo "user:*:20000:0:99999:7:::" >> $R/etc/shadow
echo "user:!::" >> $R/etc/gshadow
for g in sudo users video render input; do sed -i "s/^\($g:[^:]*:[^:]*:\)\(.*\)$/\1\2,user/; s/:,user$/:user/" $R/etc/group; done
mkdir -p $R/home/user/{Desktop,Documents,Downloads,Pictures,Projects} && cp -a $R/etc/skel/. $R/home/user/
cp $R/etc/obuntu-try/README $R/home/user/README 2>/dev/null || true
printf "# Obuntu Hardening Notes\n\n- Genuine Ubuntu 26.04.1 LTS (/etc/os-release untouched)\n- 4-hour resolute-security patch timer\n- LUKS2 + UEFI Secure Boot + Btrfs Snapper rollback\n" > $R/home/user/Documents/hardening-notes.md
printf "# Demo workspace\nRun obuntu-scaffold to generate a new app, service, plugin or theme.\n" > $R/home/user/Projects/README.md
if [ "$DESKTOP" = 1 ]; then
  # Pre-bake user configs, theme files, wallpaper PNG, and cursor links at build time
  # so the browser tab never spends HTTP round-trips running python3/rsvg-convert on boot.
  mkdir -p $R/home/user/.config/{hypr,foot,mako,obuntu/current,gtk-3.0,gtk-4.0,btop/themes} \
           $R/home/user/.local/state/obuntu $R/home/user/.icons/default
  cp -a $R/usr/share/obuntu/hypr/hyprpaper.conf $R/home/user/.config/hypr/hyprpaper.conf
  cp -a $R/usr/share/obuntu/foot/foot.ini $R/home/user/.config/foot/foot.ini
  cp -a $R/usr/share/obuntu/starship/starship.toml $R/home/user/.config/starship.toml
  cp -a $R/usr/share/obuntu/mako/config $R/home/user/.config/mako/config
  # Only what the first screen needs is started: a browser tab has very little processor time, and
  # voice, dictation, idle lock and the on-device model would hold up the bar and the dock.
  awk "!/^exec-once = / || /^exec-once = (foot --server|obuntu-shell-launcher|hyprpaper)\$/" \
    $R/usr/share/obuntu/hypr/hyprland.conf > $R/home/user/.config/hypr/hyprland.conf
  # Files obuntu-session writes before Hyprland starts. Without them Hyprland shows a red error box.
  printf "# obuntu-layout: tiling\ngeneral {\n    layout = dwindle\n}\n" > $R/home/user/.config/obuntu/window-layout.conf
  for f in obuntu/titlebars.conf obuntu/corners.conf hypr/monitors.conf hypr/obuntu-keys.conf; do
    [ -e $R/home/user/.config/$f ] || echo "# obuntu-try: defaults" > $R/home/user/.config/$f
  done
  cat > $R/home/user/.config/hypr/keyboard.conf <<CONF
# obuntu-try: pre-baked keyboard config (sourced by hyprland.conf)
input {
    kb_layout = gb
}
CONF
  cat > $R/home/user/.config/hypr/user.conf <<CONF
# obuntu-try: browser demo
monitor = , preferred, auto, 1
exec-once = obuntu-try-welcome
windowrule {
    name = try-files
    match:class = ^(thunar|Thunar)$
    float = yes
    size = monitor_w*0.44 monitor_h*0.64
    move = monitor_w*0.04 monitor_h*0.10
}
windowrule {
    name = try-welcome
    match:class = ^(obuntu-welcome)$
    float = yes
    size = monitor_w*0.46 monitor_h*0.64
    move = monitor_w*0.50 monitor_h*0.16
}
CONF
  # Generate default theme configs + 1920x1080 wallpaper PNG on the fast build host
  HOME=$R/home/user python3 - "$R" <<PY
import importlib.machinery, importlib.util, pathlib, sys
R = pathlib.Path(sys.argv[1])
sys.path.insert(0, str(R / "usr/local/lib/obuntu"))  # obuntu-theme-set imports desktop/appearance.py from here
loader = importlib.machinery.SourceFileLoader("ots", str(R / "usr/local/bin/obuntu-theme-set"))
spec = importlib.util.spec_from_loader("ots", loader)
mod = importlib.util.module_from_spec(spec)
loader.exec_module(mod)
mod.THEMES_DIR = R / "usr/share/obuntu/themes"
mod.USER_THEMES_DIR = R / "home/user/.config/obuntu/themes"
mod.CURRENT_DIR = R / "home/user/.config/obuntu/current"
mod.STATE_DIR = R / "home/user/.local/state/obuntu"
mod.PREV_FILE = mod.STATE_DIR / "previous-theme"
mod.CUR_FILE = mod.STATE_DIR / "current-theme"
mod.apply_theme("obuntu-obsidian", reload_apps=False)
PY
  # The theme was written from outside the image: take the build folder out of the paths, or the wallpaper is not found
  grep -rlI "$R/" $R/home/user/.config $R/home/user/.local | xargs -r sed -i "s#$R/#/#g"
  printf "[Icon Theme]\nInherits=Obuntu-Cursor-Drop\n" > $R/home/user/.icons/default/index.theme
  for g in gtk-3.0 gtk-4.0; do
    printf "gtk-cursor-theme-name=Obuntu-Cursor-Drop\ngtk-cursor-theme-size=24\n" >> $R/home/user/.config/$g/settings.ini
  done
  printf "\n# Obuntu shell environment\n[ -f /usr/share/obuntu/shell/bashrc.sh ] && source /usr/share/obuntu/shell/bashrc.sh\n" >> $R/home/user/.bashrc
  echo "1.0.0" > $R/home/user/.local/state/obuntu/initialized-version
fi
if [ "$DESKTOP" = 1 ]; then
  # Every settings file the desktop reads must be there
  for f in $(sed -n "s#^source = ~/#home/user/#p; s#^source = /#/#p" $R/home/user/.config/hypr/hyprland.conf $R/usr/share/obuntu/hypr/windowrules.conf); do
    [ -e "$R/${f#/}" ] || { echo "ERROR: the desktop reads /${f#/}, which is not in the image" >&2; exit 1; }
  done
fi
chown -R 1000:1000 $R/home/user && chmod 700 $R/home/user

# --- trim what a demo never reads ------------------------------------------
rm -rf $R/usr/share/doc/* $R/usr/share/man/* $R/usr/share/info/* $R/var/lib/apt/lists/*
find $R/usr/share/locale -mindepth 1 -maxdepth 1 ! -name "en*" -exec rm -rf {} +

# A compressed, read-only image (unkernel keeps changes in memory on top of it): the browser downloads only the parts
# it reads. The files a start reads come first, so they arrive as one stream (pack-image.py).
rm -f /out/$IMAGE.erofs
python3 /in/try/pack-image.py $R /in/try/first-files.txt /out/$IMAGE.erofs /in/erofs "$(cat $R/usr/lib/kw-distro)" "$(cat $R/usr/lib/kw-image)"
chown $HOST_UID:$HOST_GID /out/$IMAGE.erofs
ls -la /out/$IMAGE.erofs
'
sha256sum "$OUT_DIR/$IMAGE.erofs" | tee "$OUT_DIR/$IMAGE.erofs.sha256"
