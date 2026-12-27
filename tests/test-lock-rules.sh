#!/usr/bin/env bash
# The lock screen's own sign-in rules: they exist where the lock screen looks (or nobody could unlock), and guessing stays limited.
set -euo pipefail
O="$(cd "$(dirname "$0")/.." && pwd)/overlay"; fail() { echo "FAIL: $*" >&2; exit 1; }
name="$(sed -n 's/^ *pam:module *= *//p' "$O/usr/share/obuntu/hypr/hyprlock.conf")"; f="$O/usr/lib/pam.d/$name"
[ -n "$name" ] && [ -s "$f" ] || fail "hyprlock uses the rules '$name', which are not in the package"
grep -q "usr/lib/pam.d/$name" "$O/../scripts/build-obuntu-debs.sh" || fail "the rules are not packaged"
n=0; while read -r l; do n=$((n+1))
  v() { sed -n "s/.* $1=\([^ ]*\).*/\1/p" <<<"$l"; }
  [ "$(v deny)" -le 10 ] && [ "$(v fail_interval)" -ge 300 ] && [ "$(v unlock_time)" -ge 300 ] || fail "more than 10 guesses in 5 minutes: $l"
  grep -q "^d $(v dir) 1777 " "$O/usr/lib/tmpfiles.d/obuntu-lock.conf" || fail "nothing makes $(v dir)"
done < <(grep '^auth.*pam_faillock' "$f")
[ "$n" = 3 ] || fail "expected preauth, authfail and authsucc"
grep -q '^auth *substack *common-auth' "$f" || fail "organisation accounts can't unlock"
echo "ok: lock screen rules"
