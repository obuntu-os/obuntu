---
name: obuntu-security-ceplus
description: Enforce Cyber Essentials Plus v3.3.1, Qualys Cloud Agent compatibility, offline AI privacy, and Bubblewrap sandboxing on Obuntu.
---

# Obuntu Cyber Essentials Plus & Offline AI Skill

1. **Preserve official Ubuntu identity:** `/etc/os-release`, Canonical's signed kernel, UEFI Secure Boot, and official APT repos must stay unmodified.
2. **Isolate untrusted code & AI runs:** Use `obuntu-ai-sandbox --offline <cmd>` to hide `~/.ssh`, `~/.gnupg`, `~/.aws`, and block all outbound network traffic.
3. **Keep AI local by default:** Respect `/etc/obuntu/ai-policy.toml` (`mode = "local"`, `redact_pii = true`). Use `obuntu-ai discover`, `obuntu-ai benchmark`, and `obuntu-ai optimize <model>` for offline local inference.
4. **Audit evidence:** Run `obuntu-diag --evidence` to generate a timestamped assessor bundle after security changes.
