#!/usr/bin/env bash
# obuntu-close: apps that keep work running ask before they close, everything else closes at once. Stand-in programs only.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"; T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
C="$ROOT/overlay/usr/local/bin/obuntu-close"; mkdir -p "$T/bin" "$T/cfg/obuntu" "$T/run"
fail() { echo "FAIL: $*" >&2; exit 1; }
cat > "$T/bin/hyprctl" <<X
#!/bin/bash
case "\$*" in
  "-j activewindow") cat "$T/active" ;;
  "-j clients") echo '[{"address":"0xaa","class":"foot","title":"t"},{"address":"0xbb","class":"com.t3tools.T3Code","title":"Chat \"one\""}]' ;;
  *) echo "\$*" >> "$T/log" ;;
esac
X
printf '#!/bin/bash\nprintf "%%s\\n" "$2" >> "%s/asked"; exit "$(cat "%s/answer")"\n' "$T" "$T" > "$T/bin/obuntu-form"; chmod +x "$T/bin/"*
export PATH="$T/bin:$PATH" XDG_CONFIG_HOME="$T/cfg" XDG_RUNTIME_DIR="$T/run"
go() { rm -f "$T/log" "$T/asked"; "$C" "$@" || true; }
closed() { grep -qx "dispatch closewindow address:$1" "$T/log" 2>/dev/null; }
echo 0 > "$T/answer"; echo '{"address":"0xaa","class":"foot","title":"t"}' > "$T/active"
go; closed 0xaa || fail "a normal window did not close"; [ ! -e "$T/asked" ] || fail "a normal window asked"
go 0xbb; closed 0xbb || fail "yes did not close it"; grep -qx 'Close Chat "one"?' "$T/asked" || fail "did not ask"
for no in 1 2; do echo "$no" > "$T/answer"; go bb; [ -e "$T/asked" ] || fail "did not ask"; [ ! -e "$T/log" ] || fail "closed without a yes (answer $no)"; done
echo '{"address":"0xbb","class":"com.t3tools.T3Code","title":"x"}' > "$T/active"; go; [ ! -e "$T/log" ] || fail "the keys closed it without a yes"
( flock 9; go; [ ! -e "$T/asked" ] || fail "asked twice at once"; [ ! -e "$T/log" ] || fail "second press closed it" ) 9>"$T/run/obuntu-close.lock"
echo '{}' > "$T/active"; go; [ ! -e "$T/log" ] || fail "closed something with no window open"
printf '# mine\nfoot' > "$T/cfg/obuntu/ask-before-close"; go aa; [ -e "$T/asked" ] || fail "own list ignored"
go bb; closed 0xbb || fail "own list does not replace the default"
: > "$T/cfg/obuntu/ask-before-close"; go bb; closed 0xbb || fail "an empty list still asks"
echo "ok: closing asks first where it matters"
