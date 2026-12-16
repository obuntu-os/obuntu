# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
ST() { ipc center state | sed 's/^"//;s/"$//;s/\\"/"/g;s/\\\\/\\/g'; }
jget() { python3 -c 'import json,sys; d=json.loads(sys.stdin.read()); v=d[sys.argv[1]]; print(json.dumps(v) if isinstance(v,(list,dict)) else v)' "$1"; }
field() { ST | jget "$1"; }
sc() { echo "$1" > "$T/home/center-scenario"; }
opened() { ipc center open "$1" >/dev/null; sleep 1.6; }
has_all() {
  local hay="$1"; shift
  local needle
  for needle in "$@"; do grep -q "$needle" <<<"$hay" || return 1; done
}
has_none() {
  local hay="$1"; shift
  local needle
  for needle in "$@"; do grep -q "$needle" <<<"$hay" && return 1; done
  return 0
}
has_none_ci() {
  local hay="$1"; shift
  local needle
  for needle in "$@"; do grep -qi "$needle" <<<"$hay" && return 1; done
  return 0
}
PK="$T/home/pkexec.log"

# 1. Standard view: opens, every section reads, nothing for IT is shown
sc cloud; ipc center admin false >/dev/null; sleep 0.3
opened overview
expect "the Center is open on Overview" [ "$(field open)" = "True" -a "$(field section)" = "overview" ]
expect "Overview says who manages this computer" grep -q "Managed by Example Ltd" <<<"$(field summary)"
for s in overview join policy compliance devices users updates network remote apps diagnostics; do
  opened "$s"
  expect "$s: the section loaded with rows" [ "$(field rows)" -gt 0 -a "$(field loading)" = "False" ]
done
opened policy
expect "policy: allowed, blocked, permissions and why" has_all "$(ST)" "Your permissions" Allowed Blocked
expect "policy: the Admin and Role groups are hidden in the standard view" has_none "$(ST)" '"Admin"' '"Role groups"'
expect "policy: the standard view says more is in the Admin view" [ "$(field hidden)" -gt 0 ]
d="$(ipc ui describe)"
expect "the sections are listed as rows you can reach with the keyboard" grep -q '"name":"Compliance"' <<<"$d"
expect "the view switch is two named buttons" has_all "$d" "Standard view" "Admin view"
opened apps
expect "apps: Windows apps policy and launcher appear when obuntu-winapp is present" has_all "$(ipc ui describe)" "Open Windows apps" "Windows apps, Allowed" "Windows VM backend, Blocked"
opened compliance
expect "compliance: the five Cyber Essentials themes" has_all "$(ST)" Firewalls "Secure configuration" "Security update management" "User access control" "Malware protection"

# 2. Evidence export: confirm card shows the exact command, then the result
ipc center act evidence >/dev/null; sleep 0.5
expect "evidence: asks first, with the exact command" bash -c '[ "$1" = "confirm" ] && grep -q "obuntu-enterprise center evidence" <<<"$2"' _ "$(field step)" "$(field command)"
ipc center cancel >/dev/null; sleep 0.3
expect "cancel closes the card without running" [ -z "$(field step)" ]
ipc center act evidence >/dev/null; sleep 0.3; ipc center confirm >/dev/null; sleep 1.5
expect "evidence: the result is shown" bash -c '[ "$1" = "done" -a "$2" = "0" ] && grep -q "Evidence exported" <<<"$3"' _ "$(field step)" "$(field code)" "$(field out)"
ipc center finish >/dev/null; sleep 0.5

# 3. Admin view: more groups; admin actions need approval (pkexec) and are only offered here
: > "$PK"
ipc center admin true >/dev/null; sleep 0.4
opened policy
expect "admin policy: the Admin and Role groups appear" has_all "$(ST)" '"Admin"' '"Role groups"'
ipc center act apply >/dev/null; sleep 0.5
expect "apply: confirm card names the command and nothing ran yet" bash -c '[ "$1" = "confirm" -a ! -s "$2" ] && grep -q "pkexec obuntu-policy sync" <<<"$3"' _ "$(field step)" "$PK" "$(field command)"
ipc center confirm >/dev/null; sleep 1.6
expect "apply: went through pkexec (the approval card)" grep -q "pkexec obuntu-policy sync" "$PK"
expect "apply: the result is shown" [ "$(field step)" = "done" ]
ipc center finish >/dev/null; sleep 0.8
ipc center act plan >/dev/null; sleep 1.5
expect "plan runs with no confirmation and changes nothing (dry run)" grep -q "Dry run" <<<"$(field out)"
ipc center finish >/dev/null; sleep 0.5
ipc center act rollback >/dev/null; sleep 0.4; ipc center cancel >/dev/null; sleep 0.3
expect "rollback cancelled: nothing ran" [ -z "$(grep rollback "$PK")" ]

# 4. Admin users: directory users listed, reset password needs approval, a typed name is asked for first
opened users
expect "users: directory users and groups are listed" has_all "$(ST)" "Directory users" "Directory groups"
ipc center act newuser >/dev/null; sleep 0.4
expect "new user: asks for the name first" [ "$(field step)" = "ask" ]
ipc center answer "-bad" >/dev/null; sleep 0.3
expect "a name starting with - is refused" [ "$(field step)" = "ask" ]
ipc center answer "jo" >/dev/null; sleep 0.4
expect "new user: then asks for approval with the typed name" bash -c '[ "$1" = "confirm" ] && grep -q "obuntu-directory user add jo" <<<"$2"' _ "$(field step)" "$(field command)"
ipc center cancel >/dev/null; sleep 0.3
ipc center act pw-robin >/dev/null; sleep 0.4
expect "reset password: no password field anywhere, only a confirmation" bash -c '[ "$1" = "confirm" ] && ! grep -qi "password:" <<<"$2"' _ "$(field step)" "$(ipc ui describe)"
ipc center cancel >/dev/null; sleep 0.3

# 5. Devices (admin) lists directory computers
opened devices
expect "devices: directory computers appear in the admin view" grep -q "PC-001" <<<"$(ipc ui describe)"

# 6. A backend that has not landed yet says so clearly
sc nodir; opened users
expect "users: missing directory tools say 'Needs the Obuntu Directory update'" grep -q "Needs the Obuntu Directory update" <<<"$(ipc ui describe)"
opened apps
expect "apps: Windows apps policy waits for its update" grep -q "Needs the Windows apps update" <<<"$(ipc ui describe)"

# 7. Not managed
sc none; ipc center admin false >/dev/null; sleep 0.3; opened overview
expect "not managed: Overview says so" grep -q "Not managed" <<<"$(field summary)"
opened join
expect "not managed: the join wizard button is offered" grep -q '"name":"Join an organisation' <<<"$(ipc ui describe)"
opened policy
expect "not managed: policy says nothing is locked" grep -q "Nothing is locked" <<<"$(ipc ui describe)"

# 8. Closing
ipc center close >/dev/null; sleep 0.4
expect "close hides the window" [ "$(field open)" = "False" ]
ipc center open compliance >/dev/null; sleep 1; expect "and it opens again where asked" [ "$(field section)" = "compliance" ]
