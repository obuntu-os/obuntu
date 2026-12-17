# Obuntu Cloud (separate, optional project)

Obuntu works 100% standalone — you never need a cloud account or management server to use Obuntu.

The optional **Obuntu Cloud** server (Cloudflare Workers + D1 service, 11-section Enterprise Center web console, and self-hosted console server) lives in its own open-source repository:

- **Repository:** https://github.com/obuntu-os/obuntu-cloud
- **Optional APT package (`obuntu.dev`):** `sudo apt install obuntu-console` (installs `/opt/obuntu-console`, `/usr/sbin/obuntu-console-setup`, and `obuntu-console.service` without starting any unconfigured service; also available in **Super+Space → Apps → Install → Service**).

### Server & console capabilities (Tested locally & in integration suite)
- 11-section Enterprise Center web console (Cloudflare Workers or self-hosted `obuntu-console`)
- Per-tenant D1 databases & jurisdictions, `TenantGuard` Durable Object rate/concurrency isolation
- Signed R2 compliance evidence archive with retention locks, SIEM webhooks & Queues
- Health-gated update ring promotion, Flatpak/Snap allow-lists, confirmed remote wipe lifecycle
- TPM 2.0 attested device keys, Directory + Cloud hybrid mode, and SCIM 2.0 directory sync

This OS repository (`obuntu-os/obuntu`) keeps only the optional, dormant client (`obuntu-enterprise join --cloud …` and `obuntu-cloud.timer`), which stays inactive unless an organisation explicitly joins a server. For self-hosted Active Directory without any cloud service, see [OBUNTU-DIRECTORY.md](OBUNTU-DIRECTORY.md) and [ENTERPRISE.md](ENTERPRISE.md).
