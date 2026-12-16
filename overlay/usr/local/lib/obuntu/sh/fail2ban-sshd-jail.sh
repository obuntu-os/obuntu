#!/bin/sh
# Enable fail2ban's sshd jail only when an SSH server is actually installed.
# Debian's fail2ban ships jail.d/defaults-debian.conf with [sshd] enabled = true, but
# Obuntu workstations do not install openssh-server by default, so that jail watched a
# service that does not exist. jail.d/*.local is read after jail.d/*.conf, so this file
# overrides the Debian default either way.
# Runs as ExecStartPre of fail2ban.service, and from an APT hook after package changes
# (restarting fail2ban only when the result changed, e.g. openssh-server was installed).
set -eu

JAIL=/etc/fail2ban/jail.d/zz-obuntu-sshd.local
[ -d /etc/fail2ban/jail.d ] || exit 0

if [ -x /usr/sbin/sshd ]; then enabled=true; else enabled=false; fi
# The header still names the old flat path on purpose: the file is compared byte for byte, so
# keeping it identical means upgrades do not rewrite the jail and restart fail2ban.
want="# Managed by /usr/local/lib/obuntu/fail2ban-sshd-jail.sh (regenerated on fail2ban start)
[sshd]
enabled = ${enabled}
"

if [ -f "$JAIL" ] && [ "$(cat "$JAIL")" = "$(printf '%s' "$want")" ]; then
  exit 0
fi
tmp="$(mktemp "${JAIL}.XXXXXX")"
printf '%s' "$want" > "$tmp"
chmod 0644 "$tmp"
mv -f "$tmp" "$JAIL"

# Called from APT (not from fail2ban's own ExecStartPre): apply the change now.
if [ "${1:-}" = "--reload" ] && [ -d /run/systemd/system ]; then
  systemctl try-restart fail2ban.service >/dev/null 2>&1 || true
fi
