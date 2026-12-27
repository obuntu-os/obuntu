#!/bin/sh
# Runs before logrotate. On a computer without an SSH server Obuntu keeps fail2ban off (20-obuntu-only-when-useful.conf),
# but its package still tells logrotate to talk to it, so the first rotation of a leftover log failed the whole service.
# While fail2ban is off, move what is in the log to the previous one: nothing is lost, and logrotate skips an empty log.
set -eu
log="${1:-/var/log/fail2ban.log}"
[ -s "$log" ] || exit 0
systemctl is-active --quiet fail2ban.service && exit 0
[ -e "$log.1" ] || install -m 0640 -g "$(stat -c %g "$log")" /dev/null "$log.1"
cat "$log" >> "$log.1"
: > "$log"
