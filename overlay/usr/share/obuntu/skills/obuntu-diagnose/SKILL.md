---
name: obuntu-diagnose
description: Diagnose crashes, hardware/GPU issues, systemd failures, or Cyber Essentials Plus audit gaps on Obuntu safely using read-only local diagnostics and config snapshots.
---

# Obuntu Diagnostics & Crash Triage Skill

1. **Read local diagnostics first (zero side effects):**
   - Prefer `obuntu-mcp` read-only tools (`obuntu_system_health`, `obuntu_security_audit`, `obuntu_hardware_info`, `obuntu_journal_errors`, `obuntu_snapshots_list`).
   - Or CLI: `obuntu-diag --json`, `obuntu-monitor`, `obuntu-hardware-tune status`, `obuntu-recovery status`.
2. **Check hybrid GPU state safely:** Inspect `/sys/bus/pci/devices/*/power/runtime_status` and `AQ_DRM_DEVICES` before assuming an NVIDIA driver crash.
3. **Back up before fixing:** Before modifying `/etc/` or packages, check `obuntu-recovery status`. Run `obuntu-recovery os-snapshot "pre-fix-<issue>"` only on a Btrfs root with Snapper (standard installs are ext4, where it is not available); otherwise copy the files you will change and use `obuntu-recovery snapshot` for desktop settings.
4. **Never auto-run destructive fixes:** Present exact commands and explain what each one changes.
