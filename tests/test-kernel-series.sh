#!/usr/bin/env bash
# obuntu-kernel: which packages each choice installs and removes. Stand-in package tools, dry runs only.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"; T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT; mkdir "$T/bin"
V="$(. /etc/os-release; echo "${VERSION_ID:-26.04}")"; NV=linux-modules-nvidia-620-open-generic
sed "s#^source /usr/local/lib/obuntu#source $ROOT/overlay/usr/local/lib/obuntu#" "$ROOT/overlay/usr/local/bin/obuntu-kernel" > "$T/k"
cat > "$T/bin/dpkg-query" <<X
#!/bin/bash
args=("\${@:3}"); while read -r p; do for g in "\${args[@]}"; do [[ "\$p" == \$g ]] && { [[ "\$2" == *Package* ]] && echo "ii  \$p" || echo -n "ii "; }; done; done < "$T/installed"; exit 0
X
cat > "$T/bin/apt-cache" <<X
#!/bin/bash
grep -qx "\$2" "$T/available" && echo "  Candidate: 7.3.0-1" || echo "  Candidate: (none)"
X
chmod +x "$T/bin/"*; export PATH="$T/bin:$PATH"; unset WAYLAND_DISPLAY
fail() { echo "FAIL: $*" >&2; exit 1; }
plan() { bash "$T/k" "$1" --dry-run; }
has() { grep -qE -- "(^| )$1( |\$)" <<<"$out" || fail "expected $1 in: $out"; }
no() { ! grep -qE -- "(^| )$1( |\$)" <<<"$out" || fail "did not expect $1 in: $out"; }
E="linux-generic-hwe-$V-edge"; H="linux-generic-hwe-$V"
printf '%s\n' linux-generic "$H" "$E" $NV "$NV-hwe-$V" "$NV-hwe-$V-edge" > "$T/available"
printf '%s\n' linux-generic linux-image-generic $NV linux-modules-nvidia-620-open-7.0.0-48-generic > "$T/installed"
out="$(plan newest)"; has "$E"; has "$NV-hwe-$V-edge"; no linux-generic-; no "$NV-"
out="$(plan hwe)"; has "$H"; has "$NV-hwe-$V"; has linux-generic-; has "$NV-"
printf '%s\n' "$E" "$NV-hwe-$V-edge" >> "$T/installed"
grep -q 'nothing to do' <<<"$(plan newest)" || fail "newest is not recognised as installed"
out="$(plan generic)"; has linux-generic; has "$NV"; has "$E-"; has "$NV-hwe-$V-edge-"; no "$NV-"
printf '%s\n' linux-generic $NV > "$T/installed"; sed -i '/edge$/{/nvidia/d}' "$T/available"
grep -q 'No NVIDIA driver' <<<"$(plan newest)" || fail "switches to a kernel without an NVIDIA driver"
echo "ok: kernel choices"
