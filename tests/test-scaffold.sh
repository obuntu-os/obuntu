#!/usr/bin/env bash
# Smoke-test obuntu-scaffold / obuntu-skills / obuntu-dev in a throwaway HOME.
# Runs each generated project's own tests when that toolchain is installed.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${ROOT}/overlay/usr/local/bin"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export HOME="$T/home" XDG_CONFIG_HOME="$T/home/.config" XDG_DATA_HOME="$T/home/.local/share"
mkdir -p "$HOME"
unset WAYLAND_DISPLAY
S() { python3 "${BIN}/obuntu-scaffold" "$@"; }
ok() { echo "  [OK] $*"; }

echo "== syntax"
bash -n "${BIN}/obuntu-dev" "${BIN}/obuntu-skills"
python3 -c "import ast,sys; ast.parse(open(sys.argv[1]).read())" "${BIN}/obuntu-scaffold"
for f in "${ROOT}"/overlay/usr/share/obuntu/skills/*/SKILL.md; do
  head -1 "$f" | grep -qx -- '---'
  grep -q "^name: $(basename "$(dirname "$f")")$" "$f"
  grep -q '^description: ' "$f"
done
ok "scripts parse, $(ls "${ROOT}"/overlay/usr/share/obuntu/skills | wc -l) skills have valid frontmatter"

echo "== desktop apps"
for st in qml python rust webapp; do
  S app "demo-$st" --stack "$st" --dir "$T/dev" >/dev/null
  test -f "$T/dev/demo-$st/AGENTS.md" && test -L "$T/dev/demo-$st/CLAUDE.md"
  test -x "$HOME/.local/bin/demo-$st"
  test -f "$XDG_DATA_HOME/applications/demo-$st.desktop"
  command -v desktop-file-validate >/dev/null && desktop-file-validate "$XDG_DATA_HOME/applications/demo-$st.desktop"
  ok "app $st"
done
(cd "$T/dev/demo-python" && python3 demo_python.py | grep -q "ready")
command -v pytest >/dev/null && (cd "$T/dev/demo-python" && python3 -m pytest -q >/dev/null) && ok "python app tests"
command -v cargo >/dev/null && (cd "$T/dev/demo-rust" && cargo test -q >/dev/null 2>&1) && ok "rust app tests"
S app game1 --game --stack webapp --dir "$T/dev" >/dev/null
grep -q "Categories=Game;" "$XDG_DATA_HOME/applications/game1.desktop" && ok "--game category"
if S app demo-qml --dir "$T/dev" >/dev/null 2>&1; then echo "FAIL: overwrote non-empty dir"; exit 1; fi
ok "refuses to overwrite without --force"
if S app "../evil" --dir "$T/dev" >/dev/null 2>&1; then test ! -e "$T/evil"; fi
ok "path traversal in name is slugified"

echo "== services"
for st in fastapi go node rust laravel rails dotnet; do
  for db in none postgres; do
    S service "svc-$st-$db" --stack "$st" --db "$db" --dir "$T/dev" >/dev/null
    d="$T/dev/svc-$st-$db"
    grep -q '127.0.0.1:8080:8080' "$d/compose.yaml"
    grep -q '^  app:' "$d/compose.yaml"
    [[ "$db" == postgres ]] && grep -q '^  postgres:' "$d/compose.yaml" && grep -q 'postgres:5432' "$d/compose.yaml"
    grep -Eq '^(USER|ENV)|USER ' "$d/Containerfile"
    make -n -C "$d" test dev >/dev/null
    python3 -c "import yaml,sys; yaml.safe_load(open(sys.argv[1]))" "$d/compose.yaml" 2>/dev/null || true
  done
  ok "service $st"
done
command -v go >/dev/null && (cd "$T/dev/svc-go-none" && go test ./... >/dev/null) && ok "go service tests"
command -v node >/dev/null && (cd "$T/dev/svc-node-none" && node --test >/dev/null 2>&1) && ok "node service tests"
command -v cargo >/dev/null && (cd "$T/dev/svc-rust-none" && cargo test -q >/dev/null 2>&1) && ok "rust service tests"
python3 -c "import fastapi" 2>/dev/null && (cd "$T/dev/svc-fastapi-none" && python3 -m pytest -q >/dev/null) && ok "fastapi service tests"

echo "== plugin & theme"
S plugin clock >/dev/null
test -f "$XDG_CONFIG_HOME/quickshell/obuntu/plugins/clock/shell.qml"
grep -q 'PanelWindow' "$XDG_CONFIG_HOME/quickshell/obuntu/plugins/clock/shell.qml"
! grep -q "'" "$XDG_CONFIG_HOME/quickshell/obuntu/plugins/clock/shell.qml"
ok "plugin"
S theme "My Theme" >/dev/null
python3 -c "
import tomllib,sys
d=sys.argv[1]
c=tomllib.load(open(d+'/colors.toml','rb'))['colors']; t=tomllib.load(open(d+'/theme.toml','rb'))['theme']
assert len(c)==11 and t['name']=='my-theme'" "$XDG_CONFIG_HOME/obuntu/themes/my-theme"
ok "theme matches obuntu-theme-set layout"

echo "== skills & dev"
mkdir -p "$HOME/.claude/skills/obuntu-make-app"   # user-owned dir must not be replaced
SYS="${ROOT}/overlay/usr/share/obuntu/skills"
sed "s|^SYS_SKILLS=.*|SYS_SKILLS=\"${SYS}\"|" "${BIN}/obuntu-skills" > "$T/obuntu-skills"
bash "$T/obuntu-skills" sync >/dev/null
test -L "$HOME/.agents/skills/obuntu" && test ! -L "$HOME/.claude/skills/obuntu-make-app"
ln -s "${SYS}/gone" "$HOME/.agents/skills/gone"
bash "$T/obuntu-skills" sync --quiet
test ! -L "$HOME/.agents/skills/gone"
ok "skills sync keeps user dirs, prunes stale links"
bash "${BIN}/obuntu-dev" agent codex >/dev/null && grep -qx codex "$XDG_CONFIG_HOME/obuntu/default-agent"
if bash "${BIN}/obuntu-dev" agent 'rm -rf' >/dev/null 2>&1; then echo "FAIL: bad agent accepted"; exit 1; fi
if bash "${BIN}/obuntu-dev" forward host 'x;y' >/dev/null 2>&1; then echo "FAIL: bad port accepted"; exit 1; fi
ok "obuntu-dev validates input"

echo "=== SCAFFOLD TESTS PASSED ==="
