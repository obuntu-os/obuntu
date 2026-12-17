#!/usr/bin/env bash
# The greeter remembers the last directory (AD / FreeIPA / LDAP via SSSD) user: such accounts
# are not in getpwall() and often have UIDs above 60000. Runs the greeter's data builder
# (the python inside obuntu-greeter) against a fake NSS; touches no display or real account.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
# The python heredoc that builds greeter.json
awk '/<<.PY. \|\| fallback_tui "cannot build greeter data"/{f=1; next} f && /^PY$/{exit} f' \
  "$ROOT/overlay/usr/local/bin/obuntu-greeter" > "$T/build.py"
grep -q 'lastUser' "$T/build.py" || { echo "could not extract the greeter data builder"; exit 1; }
cat > "$T/run.py" <<'PY'
import pwd, sys, collections
P = collections.namedtuple("P", "pw_name pw_passwd pw_uid pw_gid pw_gecos pw_dir pw_shell")
local = [P("alice", "x", 1000, 1000, "Alice A,,,", "/home/alice", "/bin/bash"),
         P("svc", "x", 1001, 1001, "", "/", "/usr/sbin/nologin")]
directory = {"jdoe@corp.example": P("jdoe@corp.example", "*", 1515600001, 1515600001, "Jane Doe", "/home/jdoe", "/bin/bash"),
             "JDOE@CORP.EXAMPLE": P("jdoe@corp.example", "*", 1515600001, 1515600001, "Jane Doe", "/home/jdoe", "/bin/bash"),
             "jdoe": P("jdoe@corp.example", "*", 1515600001, 1515600001, "Jane Doe", "/home/jdoe", "/bin/bash"),
             "ALICE": P("alice", "x", 1000, 1000, "Alice A,,,", "/home/alice", "/bin/bash"),
             "locked@corp.example": P("locked@corp.example", "*", 1515600002, 1515600002, "", "/", "/usr/sbin/nologin")}
pwd.getpwall = lambda: local
def getpwnam(n):
    for p in local:
        if p.pw_name == n:
            return p
    return directory[n]
pwd.getpwnam = getpwnam
src = open(sys.argv[1]).read()
sys.argv = [sys.argv[1]] + sys.argv[2:]
exec(compile(src, "build.py", "exec"), {"__name__": "__main__"})
PY
check() {  # remembered-user, expected lastUser, expected user count
  printf '{"user": "%s", "session": "obuntu"}\n' "$1" > "$T/state.json"
  python3 "$T/run.py" "$T/build.py" "$T/out.json" "$T/pub" "$T/state.json" "Obuntu" 2>&1
  python3 - "$T/out.json" "$2" "$3" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert d["lastUser"] == sys.argv[2], (d["lastUser"], sys.argv[2])
assert len(d["users"]) == int(sys.argv[3]), [u["name"] for u in d["users"]]
PY
}
check "jdoe@corp.example" "jdoe@corp.example" 2 && echo "ok - remembers a directory user with a high UID"
du="$(python3 -c 'import json,sys; print([u for u in json.load(open(sys.argv[1]))["users"] if u.get("directory")][0]["realName"])' "$T/out.json")"
[[ "$du" == "Jane Doe" ]] && echo "ok - shows the directory user's real name"
check "jdoe" "jdoe@corp.example" 2 && echo "ok - canonicalizes short directory name to NSS pw_name"
check "JDOE@CORP.EXAMPLE" "jdoe@corp.example" 2 && echo "ok - canonicalizes uppercase UPN to NSS pw_name"
check "ALICE" "alice" 1 && echo "ok - local alias does not duplicate user"
check "alice" "alice" 1 && echo "ok - local user unchanged"
check "locked@corp.example" "alice" 1 && echo "ok - no-login directory accounts are not offered"
check "nobody-known" "alice" 1 && echo "ok - unknown names are dropped"
check "../etc/x" "alice" 1 && echo "ok - odd names are ignored"
check "-rf" "alice" 1 && echo "ok - leading dash rejected"
check "alice;id" "alice" 1 && echo "ok - shell metacharacters rejected"
