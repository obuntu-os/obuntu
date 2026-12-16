#!/usr/bin/env bash
# Apply Obuntu branding: icon, boot splash (Plymouth) and quiet-splash kernel args.
# Never touches /etc/os-release, lsb-release, base-files or GRUB_DISTRIBUTOR, so scanners
# (Qualys, CE+) still see genuine Ubuntu and the signed shim keeps finding /EFI/ubuntu.
set -euo pipefail

BRAND=/usr/share/obuntu/branding
THEME_DIR=/usr/share/plymouth/themes/obuntu

install -Dm0644 "$BRAND/obuntu-logo.svg" /usr/share/icons/hicolor/scalable/apps/obuntu.svg
install -Dm0644 "$BRAND/obuntu-mark-white.svg" /usr/share/icons/hicolor/scalable/apps/obuntu-light.svg
install -Dm0644 "$BRAND/obuntu-mark-dark.svg" /usr/share/icons/hicolor/scalable/apps/obuntu-dark.svg
install -Dm0644 "$BRAND/obuntu-logo-512.png" /usr/share/icons/hicolor/512x512/apps/obuntu.png
install -Dm0644 "$BRAND/obuntu-logo-128.png" /usr/share/icons/hicolor/128x128/apps/obuntu.png
install -Dm0644 "$BRAND/obuntu-logo-512.png" /usr/share/pixmaps/obuntu-logo.png
gtk-update-icon-cache -q /usr/share/icons/hicolor 2>/dev/null || true

# Build ONLY the default Obuntu open-tip Droplet cursor set (~3 MB, zero bibata bloat by default).
# Users can fetch White, Black or Cobalt on demand anytime via `obuntu-cursor` (Appearance -> Cursor).
if [[ -f /usr/local/lib/obuntu/desktop/build-obuntu-cursor.py ]]; then
  PYTHONDONTWRITEBYTECODE=1 python3 /usr/local/lib/obuntu/desktop/build-obuntu-cursor.py \
    --out-base /usr/share/icons \
    --variant drop
  # /usr/share/icons/default/index.theme is an alternatives symlink that may
  # point at another theme's cursor.theme (e.g. Adwaita's): never write through
  # it. Register our own file as the x-cursor-theme alternative instead.
  mkdir -p /usr/share/icons/default /usr/share/obuntu/cursor
  printf '[Icon Theme]\nName=Default\nComment=Obuntu Default Cursor Theme\nInherits=Obuntu-Cursor-Drop\n' > /usr/share/obuntu/cursor/index.theme
  update-alternatives --install /usr/share/icons/default/index.theme x-cursor-theme \
    /usr/share/obuntu/cursor/index.theme 210 >/dev/null 2>&1 || true
  update-alternatives --set x-cursor-theme /usr/share/obuntu/cursor/index.theme >/dev/null 2>&1 || true
fi

# Boot splash: reuse Ubuntu's stock two-step spinner assets (throbber, LUKS lock/entry/bullet),
# with our mark as the watermark. -n keeps our watermark.png.
if [[ -d /usr/share/plymouth/themes/spinner && -f "$THEME_DIR/obuntu.plymouth" ]]; then
  cp -n /usr/share/plymouth/themes/spinner/*.png "$THEME_DIR/" 2>/dev/null || true
  update-alternatives --install /usr/share/plymouth/themes/default.plymouth default.plymouth \
    "$THEME_DIR/obuntu.plymouth" 200 >/dev/null
  update-alternatives --set default.plymouth "$THEME_DIR/obuntu.plymouth" >/dev/null
  if ls /boot/vmlinuz-* >/dev/null 2>&1 && command -v update-initramfs >/dev/null 2>&1; then
    update-initramfs -u -k all >/dev/null 2>&1 || true
  fi
fi

if [[ -d /boot/grub ]] && command -v update-grub >/dev/null 2>&1; then
  update-grub >/dev/null 2>&1 || true
fi
echo "Obuntu branding applied."
