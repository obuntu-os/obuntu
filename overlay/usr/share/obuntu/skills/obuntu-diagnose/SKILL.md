---
name: obuntu-diagnose
description: Diagnose crashes, hardware/GPU issues, systemd failures, or Cyber Essentials Plus audit gaps on Obuntu safely using read-only telemetry and Btrfs rollback snapshots.
---

# Obuntu Diagnostics & Crash Triage Skill

1. **Read telemetry first (zero side effects):**
   - Prefer `obuntu-mcp` read-only tools (`obuntu_system_health`, `obuntu_security_audit`, `obuntu_hardware_info`, `obuntu_journal_errors`, `obuntu_snapshots_list`).
   - Or CLI: `obuntu-diag --json`, `obuntu-monitor`, `obuntu-hardware-tune status`, `obuntu-recovery status`.
2. **Check hybrid GPU state safely:** Inspect `/sys/bus/pci/devices/*/power/runtime_status` and `AQ_DRM_DEVICES` before assuming an NVIDIA driver crash.
3. **Snapshot before fixing:** Always run `obuntu-recovery os-snapshot "pre-fix-<issue>"` before modifying `/etc/` or packages.
4. **Never auto-run destructive fixes:** Present exact commands and explain what each one changes.
