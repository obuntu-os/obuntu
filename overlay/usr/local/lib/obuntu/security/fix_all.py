#!/usr/bin/env python3
"""obuntu-security fix-all: one-click remediation for all auto-fixable Obuntu CE+ / security checks.

Reads the current obuntu-diag report, fixes every safely auto-remediable issue in one pass
(pending security & system updates, automatic updates, UFW firewall, AppArmor confinement,
failed systemd services / stale coredump units, signed security backports, old kernels,
stale malware signatures, and Trivy patchable CVEs), refreshes /run/obuntu/diagnostics.json
and /run/obuntu/monitor.json so the top-bar alert and Security panel update immediately,
and lists any remaining manual-only items (e.g. UEFI Secure Boot, LUKS2, Qualys activation).
"""
import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys


TRIVY_STATE = pathlib.Path("/run/obuntu/trivy.json")

MANUAL_HINTS = {
    "CE-01": "Check official Ubuntu APT mirrors in /etc/apt/sources.list.d/ubuntu.sources.",
    "CE-06": "Open Security > Secure Boot to enable UEFI Secure Boot in firmware.",
    "CE-07": "LUKS2 full-disk encryption is configured at install time.",
    "CE-08": "Review and remove NOPASSWD lines in /etc/sudoers and /etc/sudoers.d/.",
    "QL-01": "Activate Qualys Cloud Agent: sudo obuntu-qualys-check --setup.",
    "SY-02": "Review /var/lib/obuntu/install-warnings.log or run sudo obuntu-repair.",
    "VS-02": "Inspect uncovered third-party APT sources via: obuntu-security vulns.",
    "VS-03": "Inspect held or kept-back packages via: apt-mark showhold && apt-get -s upgrade.",
    "VS-05": "Hand-installed packages (not in APT) must be updated manually or via their source repo.",
}


def load_diag(diag_json: str | None = None) -> dict:
    if diag_json:
        return json.loads(pathlib.Path(diag_json).read_text(encoding="utf-8"))
    for bin_name in (shutil.which("obuntu-diag"), "/usr/local/bin/obuntu-diag"):
        if bin_name and os.path.isfile(bin_name):
            r = subprocess.run([bin_name, "--json"], capture_output=True, text=True, timeout=60)
            if r.returncode == 0 and r.stdout.strip():
                return json.loads(r.stdout)
            break
    cached = pathlib.Path("/run/obuntu/diagnostics.json")
    if cached.is_file():
        return json.loads(cached.read_text(encoding="utf-8"))
    return {"checks": [], "pending_security": 0, "pending_total": 0, "failed_units": []}


def load_trivy_crit_high(trivy_path: pathlib.Path = TRIVY_STATE) -> int:
    try:
        d = json.loads(trivy_path.read_text(encoding="utf-8"))
        if not d.get("installed"):
            return 0
        return int(d.get("critical", 0)) + int(d.get("high", 0))
    except Exception:
        return 0


def build_plan(diag: dict, trivy_crit_high: int = 0) -> tuple[list[dict], list[dict]]:
    """Return (auto_steps, manual_items) from an obuntu-diag JSON dict."""
    checks = diag.get("checks") or []
    failing = {c.get("id"): c for c in checks if not c.get("pass")}
    pending_sec = int(diag.get("pending_security") or 0)
    pending_tot = int(diag.get("pending_total") or 0)

    steps: list[dict] = []
    manual: list[dict] = []

    if "CE-02" in failing:
        steps.append({
            "id": "CE-02",
            "label": "Enable automatic security updates",
            "cmd": ["bash", "-lc", "DEBIAN_FRONTEND=noninteractive dpkg-reconfigure -f noninteractive unattended-upgrades && systemctl enable --now obuntu-instant-update.timer"],
        })

    if "CE-04" in failing:
        steps.append({
            "id": "CE-04",
            "label": "Enable UFW host firewall (default deny inbound)",
            "cmd": ["bash", "-lc", "ufw default deny incoming && ufw default allow outgoing && ufw --force enable"],
        })

    if "CE-05" in failing:
        steps.append({
            "id": "CE-05",
            "label": "Enable AppArmor confinement",
            "cmd": ["bash", "-lc", "systemctl enable --now apparmor && ([ -x /usr/local/lib/obuntu/sh/obuntu-confine ] && /usr/local/lib/obuntu/sh/obuntu-confine apply || true)"],
        })

    if "SY-01" in failing:
        failed_units = list(diag.get("failed_units") or [])
        if not failed_units and failing["SY-01"].get("detail"):
            failed_units = [u.strip() for u in str(failing["SY-01"]["detail"]).split(",") if u.strip() and u.strip() != "0 failed"]
        coredump_units = [u for u in failed_units if u.startswith("systemd-coredump@")]
        real_units = [u for u in failed_units if not u.startswith("systemd-coredump@")]
        if coredump_units:
            steps.append({
                "id": "SY-01",
                "label": "Clear failed transient coredump units",
                "cmd": ["systemctl", "reset-failed", *coredump_units],
            })
        if real_units or not coredump_units:
            steps.append({
                "id": "SY-01",
                "label": "Restart failed system services",
                "cmd": ["obuntu-restart", "failed"],
            })

    if "VS-01" in failing:
        detail = str(failing["VS-01"].get("detail") or "")
        steps.append({
            "id": "VS-01",
            "label": "Refresh and enable Obuntu signed security backports",
            "cmd": ["bash", "-lc", "obuntu-security backports auto && obuntu-security backports refresh"],
        })
        if "without an Obuntu backport yet" in detail:
            manual.append({
                "id": "VS-01",
                "title": failing["VS-01"].get("fail_name") or failing["VS-01"].get("name") or "Ubuntu Pro-only notices",
                "hint": "Notices without an Obuntu backport yet require Ubuntu Pro or waiting for the next signed backport.",
            })

    if "CE-03" in failing or pending_sec > 0 or pending_tot > 0 or "VS-01" in failing:
        steps.append({
            "id": "CE-03",
            "label": "Install pending security and system updates",
            "cmd": ["env", "OBUNTU_IN_PANEL=1", "obuntu-update", "--now"],
        })

    if "VS-04" in failing:
        steps.append({
            "id": "VS-04",
            "label": "Remove superseded old kernels",
            "cmd": ["env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "autoremove", "--purge", "-y"],
        })

    if "AV-01" in failing:
        steps.append({
            "id": "AV-01",
            "label": "Refresh malware signatures and protection",
            "cmd": ["obuntu-malware", "root-update"],
        })

    if trivy_crit_high > 0:
        steps.append({
            "id": "TRIVY",
            "label": f"Auto-patch {trivy_crit_high} Critical/High Trivy CVE(s)",
            "cmd": ["obuntu-trivy", "autopatch"],
        })

    for cid, c in failing.items():
        if cid in MANUAL_HINTS:
            manual.append({
                "id": cid,
                "title": c.get("fail_name") or c.get("name") or cid,
                "hint": MANUAL_HINTS[cid],
            })

    return steps, manual


def refresh_telemetry(dry_run: bool = False) -> None:
    cmds = [
        ["obuntu-diag", "--write"],
        ["obuntu-monitor"],
    ]
    for cmd in cmds:
        if dry_run:
            print(f"[dry-run] {' '.join(cmd)}", flush=True)
            continue
        if shutil.which(cmd[0]) or os.path.isfile(f"/usr/local/bin/{cmd[0]}"):
            exe = shutil.which(cmd[0]) or f"/usr/local/bin/{cmd[0]}"
            subprocess.run([exe, *cmd[1:]], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=45)


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="obuntu-security fix-all", description="One-click remediation for auto-fixable Obuntu security issues")
    p.add_argument("--dry-run", action="store_true", help="Print planned fixes without applying changes")
    p.add_argument("--json", action="store_true", help="Emit JSON summary (implies non-interactive output)")
    p.add_argument("--diag-json", default=None, help="Read diagnostics JSON from a file (tests)")
    p.add_argument("--trivy-json", default=str(TRIVY_STATE), help="Read Trivy state JSON from a file (tests)")
    p.add_argument("--only", action="append", default=[], metavar="ID",
                   help="Run only this check's fix (Security Center's Fix button); repeatable")
    args = p.parse_args(argv)

    diag = load_diag(args.diag_json)
    trivy_n = load_trivy_crit_high(pathlib.Path(args.trivy_json))
    steps, manual = build_plan(diag, trivy_n)
    if args.only:
        steps = [s for s in steps if s["id"] in args.only]
        manual = [m for m in manual if m["id"] in args.only]

    if args.json and args.dry_run:
        print(json.dumps({"steps": steps, "manual": manual}, indent=2))
        return 0

    if not steps and not manual:
        msg = "All security checks are already passing."
        if args.json:
            print(json.dumps({"ok": True, "fixed": [], "failed": [], "manual": [], "message": msg}))
        else:
            print(msg, flush=True)
        refresh_telemetry(dry_run=args.dry_run)
        return 0

    fixed = []
    failed = []
    for i, step in enumerate(steps, 1):
        if not args.json:
            print(f"[{i}/{len(steps)}] {step['label']}...", flush=True)
        if args.dry_run:
            if not args.json:
                print(f"  [dry-run] {' '.join(step['cmd'])}", flush=True)
            fixed.append(step["id"])
            continue
        try:
            r = subprocess.run(step["cmd"], check=False)
            if r.returncode == 0:
                fixed.append(step["id"])
            else:
                failed.append({"id": step["id"], "label": step["label"], "code": r.returncode})
                if not args.json:
                    print(f"  Warning: {step['label']} exited with code {r.returncode}.", flush=True)
        except Exception as exc:
            failed.append({"id": step["id"], "label": step["label"], "error": str(exc)})
            if not args.json:
                print(f"  Warning: {step['label']} failed: {exc}", flush=True)

    refresh_telemetry(dry_run=args.dry_run)

    if args.json:
        print(json.dumps({"ok": len(failed) == 0, "fixed": fixed, "failed": failed, "manual": manual}, indent=2))
    else:
        print(f"\nFinished: {len(fixed)} fix step(s) ran" + (f", {len(failed)} warning(s)." if failed else "."), flush=True)
        if manual:
            print("\nStill needs a manual step:", flush=True)
            for m in manual:
                print(f"  - {m['id']} ({m['title']}): {m['hint']}", flush=True)

    return 0 if not failed else 1


if __name__ == "__main__":
    raise SystemExit(main())
